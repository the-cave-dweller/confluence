//! Every sentence this crate hands out, in English. The interfaces look them up
//! to translate them, so nothing else may write one: `TEXTS.md` beside the
//! sources has the Spanish of each.
//!
//! A sentence has at most one `{}`, for a name or a number; an interface finds
//! no other kind. What happened in a chat ("Ana left") is not here: `convert`
//! puts those lines together, some with two names, and the interfaces show them
//! as they come.

macro_rules! words {
    ($($name:ident = $text:literal;)*) => {
        $(pub const $name: &str = $text;)*
        #[cfg(test)]
        const ALL: &[&str] = &[$($name),*];
    };
}

words! {
    // The connection

    OFFLINE = "Telegram is offline";
    NO_CONNECTION = "the connection to Telegram failed";
    CONNECTION_REFUSED = "Telegram refused the connection: {}";
    SESSION_UNREADABLE = "opening the Telegram session";
    BAD_SERVER_ADDRESS = "stored server address";
    LOGOUT_UNCONFIRMED = "Telegram did not confirm the logout, end the session under Devices on the phone";

    // Pauses the server asks for

    WAIT_SECOND = "Telegram asks to wait 1 second before trying again";
    WAIT_SECONDS = "Telegram asks to wait {} seconds before trying again";
    WAIT_MINUTE = "Telegram asks to wait 1 minute before trying again";
    WAIT_MINUTES = "Telegram asks to wait {} minutes before trying again";
    WAIT_HOUR = "Telegram asks to wait 1 hour before trying again";
    WAIT_HOURS = "Telegram asks to wait {} hours before trying again";
    SLOW_SECOND = "this group is in slow mode, wait 1 second";
    SLOW_SECONDS = "this group is in slow mode, wait {} seconds";
    SLOW_MINUTE = "this group is in slow mode, wait 1 minute";
    SLOW_MINUTES = "this group is in slow mode, wait {} minutes";
    SLOW_HOUR = "this group is in slow mode, wait 1 hour";
    SLOW_HOURS = "this group is in slow mode, wait {} hours";

    // What the server refuses

    ACCOUNT_LIMITED = "Telegram limited this account: for now it can only write to people who have its number";
    MAY_NOT_WRITE = "you may not write in this chat";
    ONLY_ADMINS_WRITE = "Only administrators can write in this chat";
    ONLY_ADMINS_DO = "Only an administrator can do that";
    LEFT_THE_CHAT = "you are no longer in this chat";
    BLOCKED = "this person cannot be written to: one of you blocked the other";
    NO_VOICE_FOR_PERSON = "This person does not accept voice messages";
    ONLY_PAID_FOR_PERSON = "This person only accepts paid messages";
    NO_PHOTOS = "This chat does not allow photos";
    NO_VIDEOS = "This chat does not allow videos";
    NO_FILES = "This chat does not allow files";
    NO_AUDIO = "This chat does not allow audio";
    NO_VOICE = "This chat does not allow voice messages";
    NO_ROUND_VIDEOS = "This chat does not allow round videos";
    NO_STICKERS = "This chat does not allow stickers";
    NO_GIFS = "This chat does not allow GIFs";
    NO_POLLS = "This chat does not allow polls";
    NO_GAMES = "This chat does not allow games";
    NO_BOT_RESULTS = "This chat does not allow results of bots";
    NO_MEDIA_AT_ALL = "This chat does not allow media of any kind";
    NOT_THIS_KIND = "this chat does not allow that kind of message";
    NOT_THIS_REACTION = "This chat does not allow that reaction";
    TEXT_TOO_LONG = "the text is too long for Telegram";
    ONLY_FOR_EVERYONE = "In this chat a message can only be deleted for everyone";
    TOO_LATE_TO_DELETE = "Telegram no longer lets this message be deleted for everyone";
    TOO_LATE_TO_EDIT = "This message can no longer be edited";
    EMPTY_MESSAGE = "A message cannot be empty; delete it instead";
    MESSAGES_GONE = "These messages are gone";
    NOT_PINNED_HERE = "This message cannot be pinned here";
    NOT_ONCE = "This cannot be sent as view once here";
    NO_FORWARDING = "This chat does not allow forwarding";
    NOT_ACCEPTED = "Telegram did not accept this";
    REQUEST_STAYS = "Telegram has no way to take this request back";

    // Folders

    NO_RULES_IN_SHARED = "A shared folder has no rules";
    FOLDER_EMPTY = "A folder needs a chat or a kind of chat";
    FOLDER_FULL = "This folder cannot hold more chats";
    FOLDER_STAYS = "This folder cannot be deleted from here";
    NO_SUCH_FOLDER = "There is no such folder";

    // People, groups and channels

    BAD_PICTURE = "This picture cannot be used";
    NOT_DONE_WAIT = "Not done: Telegram asks to wait";
    LIMITED = "Telegram limited this account";
    GROUP_FULL = "This group is full";
    PERSON_IN_TOO_MANY = "This person is in too many groups and channels";
    BANNED_HERE = "This person was banned here; lift that first";
    HERE_ALREADY = "This person is here already";
    STILL_BANNED = "This person was removed but is still banned here; lift the ban so that they can come back";
    TOO_MANY_BOTS = "There are too many bots here";
    PASSWORD_TOO_NEW = "This needs a two-step password that is older than a week";
    DEVICE_TOO_NEW = "This device was linked too recently for that; try again tomorrow";
    RIGHTS_STAY = "You cannot change the rights of this person";
    TOO_MANY_ADMINS = "There are too many administrators";
    BAD_TAG = "This tag cannot be used";
    NAME_TAKEN = "This name is taken";
    BAD_NAME = "This name cannot be used";
    TOO_MANY_PUBLIC = "You have too many public groups and channels";
    BAD_TIME = "This time cannot be chosen here";
    ONLY_THE_OWNER = "Only the owner of this group can turn that on";
    LINK_CHANGED = "{} changed an invitation link";
    MEMBER_CHANGED = "{} changed what a member can do";
    MESSAGE_DELETED = "{} deleted a message";
    MESSAGE_EDITED = "{} edited a message";
    NOT_BY_THE_FILTER = "This message was not removed by the spam filter";
    IN_TOO_MANY = "You are in too many groups and channels";
    BANNED_FROM_CHAT = "You were banned from this chat";
    STEP_IN_THE_APP = "This chat asks for a step that only the Telegram app can show";
    SOMETHING_CHANGED = "Something changed in this chat; see it on the phone";
    NUMBER_UNKNOWN = "This number is not on Telegram, or its owner hides it";
    ONLY_WITH_PREMIUM = "Only with Telegram Premium";
    MONDAY = "Monday: {}";
    TUESDAY = "Tuesday: {}";
    WEDNESDAY = "Wednesday: {}";
    THURSDAY = "Thursday: {}";
    FRIDAY = "Friday: {}";
    SATURDAY = "Saturday: {}";
    SUNDAY = "Sunday: {}";

    // Chats and messages

    NOT_A_CHAT = "not a Telegram chat: {}";
    NOT_A_MESSAGE = "not a Telegram message: {}";
    NOT_FOR_THIS_KIND = "not supported for this kind of message";
    NOT_FOR_THIS_CHAT = "this cannot be done with this chat";
    CHAT_UNKNOWN = "this chat is not known yet";
    NOT_CONFIRMED = "Telegram did not confirm the message";
    SENT_BUT_NOT_FOUND = "Telegram already has this message, but it could not be found in the chat";
    YOU = "You";
    SAVED_MESSAGES = "Saved Messages";
    DELETED_ACCOUNT = "Deleted account";
    SOME_USER = "User {}";
    SOME_CHAT = "Chat {}";

    // Files

    FILE_EMPTY = "the file is empty";
    FILE_TOO_LARGE = "the file is too large to send";
    UPLOADING = "uploading the file";
    NO_SUCH_MESSAGE = "no such message";
    NOTHING_TO_DOWNLOAD = "the message has no media";
    NOT_DOWNLOADABLE = "this file cannot be downloaded";
    KEPT_ELSEWHERE = "the server keeps this file elsewhere";
    DOWNLOAD_EMPTY = "the server sent an empty file";
    DOWNLOAD_TOO_SLOW = "the download took too long";

    // Stickers

    NOT_A_STICKER_PICTURE = "not a picture that can become a sticker";
    STICKER_NOT_TAKEN = "Telegram does not take this file as a sticker";
    STICKER_GONE = "the sticker is gone";
    STICKER_UNAVAILABLE = "the sticker is no longer available";
    STICKER_NOT_WEBP = "a sticker is not a WebP picture";
    ANIMATION_EMPTY = "the animation is empty";
    ANIMATION_UNCONVERTIBLE = "the animation cannot be converted";
    PACK_NOT_RETURNED = "Telegram did not return the sticker pack";
    PACK_EMPTY = "the sticker pack is empty";
    NO_ROOM_FOR_PACKS = "there is no room for more sticker packs";
    PACK_NAME_REFUSED = "Telegram did not take a name for the sticker pack";
    PACK_GONE = "This pack no longer exists";
    PACK_NOT_TAKEN = "Telegram did not accept this pack";
    PACK_NOT_COPIED = "Only sticker packs can be copied";
    PACK_IS_HERE = "This pack is already on the account";
    PACK_NOT_OURS = "Only packs copied from here can be deleted";
    PACK_TITLE = "Stickers";
    COPIES_UNKNOWN = "the account's own sticker packs hold copies that cannot be told apart; this one may be among \
                      them";
    NO_RANDOM_SOURCE = "the system's random source";

    // What a message holds that is not shown as it is

    LOCATION = "Location";
    LIVE_LOCATION = "Live location";
    POLL = "Poll: {}";
    CHECKLIST = "Checklist: {}";
    GAME = "Game: {}";
    INVOICE = "Invoice: {}";
    PAID_MEDIA = "Paid media";
    STORY = "Story";
    GIVEAWAY = "Giveaway";
    LIVE_STREAM = "Live stream";
    NOT_SUPPORTED = "Message not supported here";
    EXPIRED_PHOTO = "Expired photo";
    EXPIRED_VOICE = "Expired voice message";
    EXPIRED_VIDEO = "Expired video";
    EXPIRED_FILE = "Expired file";

    // Signing in

    CONNECTING = "Connecting to Telegram…";
    SIGNING_IN = "Signing in…";
    CHECKING_CODE = "Checking the code…";
    CHECKING_PASSWORD = "Checking the password…";
    CODE_BY_APP = "Enter the code Telegram sent to your other devices";
    CODE_BY_SMS = "Enter the code you got by SMS";
    CODE_BY_CALL = "Enter the code from the phone call";
    CODE_IS_CALLER = "Enter the number that has just called you";
    CODE_ENDS_CALLER = "Enter the last {} digits of the number that has just called you";
    CODE_ON_FRAGMENT = "Enter the code you got on Fragment";
    WORD_BY_SMS = "Enter the word you got by SMS";
    PHRASE_BY_SMS = "Enter the phrase you got by SMS";
    CODE_BY_MAIL = "Enter the code sent to {}";
    PASSWORD = "Enter your two-step verification password";
    PASSWORD_HINT = "(hint: {})";
    CODE_EXPIRED = "That code has expired and another one is on its way.";
    CODE_WRONG = "That code is not right.";
    PASSWORD_WRONG = "That password is not right.";
    NOT_A_LOGIN = "not a Telegram login";
    NOBODY_SIGNED_IN = "Telegram did not say who signed in";
    PHONE_INCOMPLETE = "enter the phone number with its country code";
    NO_ANSWER = "Telegram does not answer; check the network and try again";
    SENT_AROUND = "Telegram keeps sending us to other servers";
    API_ID_REFUSED = "Telegram does not accept those API credentials; check them at my.telegram.org";
    API_ID_PUBLIC = "Telegram blocked those API credentials because they were made public";
    PHONE_REFUSED = "Telegram does not accept that phone number; enter it with its country code";
    PHONE_BANNED = "Telegram banned this phone number";
    NO_ACCOUNT = "this number has no Telegram account; create one with the Telegram app on a phone first";
    TOO_MANY_ATTEMPTS = "too many attempts; wait some hours before trying again";
    PROGRAM_TOO_OLD = "Telegram asks for a newer version of this program";
    MAIL_NEEDED = "Telegram wants an e-mail address for this account; add it with the Telegram app first";
    CODE_COSTS = "Telegram asks to pay for the code of this number; sign in with a QR code instead";
    PASSWORD_UNSUPPORTED = "Telegram checks this account's password in a way not supported here";
    WHILE_SIGNING_IN = "signing in";
    NOBODY_SCANNED = "the time to scan the code ran out";
    CANCELLED = "cancelled";
    API_ID_MISSING = "Telegram needs API credentials: get an api_id and api_hash at https://my.telegram.org (API \
                      development tools) and enter them here";
    API_ID_HALF = "enter both the api_id and the api_hash";
    API_ID_INVALID = "those API credentials are not valid: the api_id is a number and the api_hash has 32 hexadecimal \
                      digits";
}

// These stand with their Spanish in the service's own list of texts.
pub const TOPIC_CLOSED: &str = "This topic is closed";
pub const PINS_FULL: &str = "The limit of pinned chats is reached";
pub const FOLDERS_FULL: &str = "The limit of folders is reached";
pub const NAME_EMPTY: &str = "The name cannot be empty";
pub const ABOUT_TOO_LONG: &str = "The description is too long";
pub const BAD_INVITATION: &str = "This invitation is not valid or has expired";

/// A line for each day of the week, from Monday on.
pub const DAYS: [&str; 7] = [MONDAY, TUESDAY, WEDNESDAY, THURSDAY, FRIDAY, SATURDAY, SUNDAY];

/// Puts a name or a number into the sentence.
pub fn fill(sentence: &str, value: impl ToString) -> String {
    sentence.replacen("{}", &value.to_string(), 1)
}

/// The wordings of a pause, for one and for more, by unit.
type Pause = [[&'static str; 2]; 3];

const WAIT: Pause = [[WAIT_SECOND, WAIT_SECONDS], [WAIT_MINUTE, WAIT_MINUTES], [WAIT_HOUR, WAIT_HOURS]];
const SLOW: Pause = [[SLOW_SECOND, SLOW_SECONDS], [SLOW_MINUTE, SLOW_MINUTES], [SLOW_HOUR, SLOW_HOURS]];

/// A wait in whole units, exact up to a minute and a half.
fn pause(wordings: Pause, seconds: u32) -> String {
    let (count, unit) = match seconds.max(1) {
        60 => (1, 1),
        s @ 1..=90 => (s, 0),
        3600 => (1, 2),
        s @ 91..=5400 => (s.div_ceil(60), 1),
        s => (s.div_ceil(3600), 2),
    };
    let [one, more] = wordings[unit];
    if count == 1 { one.to_string() } else { fill(more, count) }
}

/// The account has to wait before it asks for anything.
pub fn wait(seconds: u32) -> String {
    pause(WAIT, seconds)
}

/// The next message to a group has to wait.
pub fn slow_mode(seconds: u32) -> String {
    pause(SLOW, seconds)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn every_sentence_has_its_spanish() {
        let list = include_str!("../TEXTS.md");
        let rows: Vec<(&str, &str)> = list.lines().filter_map(|l| l.split_once('\t')).collect();
        let spanish: HashMap<&str, &str> = rows.iter().copied().collect();
        assert_eq!(spanish.len(), rows.len(), "a sentence stands there twice");
        for english in ALL {
            let spanish = spanish.get(english).unwrap_or_else(|| panic!("no Spanish for: {english}"));
            let holes = |s: &str| s.matches("{}").count();
            assert!(!spanish.trim().is_empty() && holes(english) <= 1, "{english}");
            assert_eq!(holes(english), holes(spanish), "{english}");
        }
        // Nor does one stay behind that nobody says any more.
        for (english, _) in rows {
            assert!(ALL.contains(&english), "nobody says: {english}");
        }
        // Two rows for the same words could differ.
        let elsewhere = [TOPIC_CLOSED, PINS_FULL, FOLDERS_FULL, NAME_EMPTY, ABOUT_TOO_LONG, BAD_INVITATION];
        assert!(!elsewhere.iter().any(|own| list.contains(own)));
    }
}
