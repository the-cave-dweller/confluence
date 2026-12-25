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

    // Messages

    NO_REPLY_TARGET = "could not find the message to reply to";
    EMPTY_FILE = "the file is empty";
    BAD_STICKER = "the sticker is not a valid image";
    NOT_OWN = "Only your own messages can be edited";
    NOT_TEXT = "Only text messages can be edited";
    NOT_EDITED = "could not edit the message";
    TOO_LATE_TO_EDIT = "It can no longer be edited";
    TOO_LONG = "The text is too long";
    NOT_DELETED = "could not delete the message";
    TOO_LATE_TO_DELETE = "It can no longer be deleted for everyone";
    DELETED_HERE = "Deleted here, but the network refused it";
    NO_REACTION = "could not send the reaction";
    REACTION_KEPT = "could not remove the reaction";
    REACTION_NOT_ALLOWED = "This reaction is not allowed here";
    NOT_FOUND = "could not find the message on the server";
    NO_FILE = "The message has no file";
    FILE_LOCKED = "the file is encrypted and its key is missing";
    NOT_DOWNLOADED = "could not download the file";
    DOWNLOAD_SLOW = "the download took too long";

    // Chats

    NOT_IN_CHAT = "the account is not in this chat";
    NO_OLDER = "could not load older messages";
    NOT_MARKED_READ = "could not mark the chat as read";
    NOT_CHANGED = "could not change the chat";
    NOT_ARCHIVED = "The server did not accept archiving this chat";
    INVITED = "You were invited to this chat";
    ASKED = "You asked to join";
    NOT_DELETED_FOR_ALL = "The network did not delete this chat for everyone";
    NO_UNBLOCKING = "This network does not allow unblocking from here";
    REPORT = "Report";
    REPORT_AND_BLOCK = "Report and block";
    NO_REPORTS = "This server does not take reports";
    NOT_HERE = "You cannot do this in this chat";

    // People and groups

    CANNOT_ADD = "This person cannot be added here";
    OTHER_NETWORK = "Only people of the same network can be added here";
    NO_HANDING_OVER = "Ownership cannot be handed over here";
    NO_TEMPORARY_BANS = "This network has no temporary bans";
    NO_REVOKING = "This address cannot be revoked";
    NO_SUCH_TIME = "This time is not offered here";
    NAME_TAKEN = "That name is taken";
    BAD_PICTURE = "This picture cannot be used";
    MIXED_NETWORKS = "A group cannot mix networks";
    SOME_NOT_ADDED = "Some people could not be added";
    LEADS_NOWHERE = "This address leads nowhere";
    INVITATION_NEEDED = "You need an invitation";
    NOT_YOURS = "You are not in this chat";
    NO_CHAT_YET = "There is no chat with this person yet";

    // Lines in a chat

    CREATED = "The group was created";
    RENAMED = "The name was changed";
    NAME_REMOVED = "The name was removed";
    NEW_PICTURE = "The picture was changed";
    PICTURE_REMOVED = "The picture was removed";
    NEW_DESCRIPTION = "The description was changed";
    JOINED = "Somebody joined";
    ADDED = "Somebody was added";
    LEFT = "Somebody left";
    REMOVED = "Somebody was removed";
    UNBANNED = "A ban was lifted";
    INVITATION_DECLINED = "An invitation was declined";
    INVITATION_TAKEN_BACK = "An invitation was taken back";
    NEW_PERSON_NAME = "Somebody changed their name";
    PROMOTED = "Somebody is an administrator now";
    DEMOTED = "Somebody is no longer an administrator";
    NEW_SETTINGS = "The settings of the group were changed";
    PINNED = "A message was pinned";
    UNPINNED = "A message was unpinned";
    ENCRYPTED = "Messages are end-to-end encrypted";
    NEW_TIMER = "The time for disappearing messages was changed";
    MOVED = "This chat continues in another room";
    CALL_STARTED = "A call has started";
    DECLINE = "Decline";
    CALL_OVER = "This call has ended";

    // What cannot be read or opened

    KEY_WITHHELD = "The sender did not share the key with this device";
    BEFORE_DEVICE = "Sent before this device was added";
    KEY_AWAITED = "Waiting for this message's key";
    OPEN_ON_PHONE = "Open this on your phone";

    // Sticker packs

    NO_PACK = "This pack cannot be found";
    NO_OWN_PACKS = "This account cannot keep packs of its own";
    PACK_UNCHANGED = "The sticker pack could not be changed";

    // Everything else

    REFUSED = "The network refused it";
    NO_ANSWER = "The network did not answer in time";
    NO_LOGOUT = "could not close the session on the server";
    STILL_LOCKED = "could not unlock the encrypted history";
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
