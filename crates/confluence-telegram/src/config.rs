//! What the server allows: how long, how large, how many.
//!
//! It says so in two parts, a fixed object and a loose collection of numbers.
//! Both are kept as they came. `Config::pick` reads out of them what counts for
//! this account; where the server is silent, the official client's own values
//! stand in.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use confluence_core::model::AccountLimits;
use grammers_tl_types as tl;
use tl::{Deserializable, Serializable};

use crate::background::Errand;
use crate::link::{Link, explain};
use crate::shared::{Shared, check, now_ms};
use crate::store::SideStore;

/// Older than this it is asked for again when something needs it.
const GOOD_FOR: i64 = 3600 * 1000;
/// Files travel in parts of this size, and the server counts parts.
const PART: u64 = 512 * 1024;
const TWO_DAYS: i32 = 48 * 3600;

// Rows of the store's `state`.
const FIXED: &str = "config";
const LOOSE: &str = "app_config";
const LOOSE_HASH: &str = "app_config_hash";
const ASKED: &str = "config_at";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    fixed: Option<tl::types::Config>,
    /// The numbers of the other part, by name.
    loose: HashMap<String, f64>,
    /// In whose name groups are kept free of spam.
    spam_filter: Option<i64>,
}

/// What is allowed to an account, with a subscription or without. Durations
/// are in seconds; `None` has no end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub text: u32,
    pub caption: u32,
    pub file: u64,
    pub edit_window: Option<u32>,
    /// To delete a message for everybody, in groups and with people.
    pub delete_window: Option<u32>,
    pub delete_window_private: Option<u32>,
    /// Whether what the other side wrote in a private chat may be deleted for
    /// both.
    pub delete_theirs: bool,
    pub pinned_chats: u32,
    /// In the archive and in each folder.
    pub pinned_in_folder: u32,
    pub pinned_topics: u32,
    pub folders: u32,
    pub chats_in_folder: u32,
    /// Groups and channels an account may be in.
    pub channels: u32,
    pub favorite_stickers: u32,
    pub gifs: u32,
    /// Reactions of one person to one message.
    pub reactions_each: u32,
    /// Different ones on one message, of everybody together.
    pub reaction_kinds: u32,
    pub poll_answers: u32,
    /// Characters of a quote.
    pub quote: u32,
    /// Messages in one request to forward them.
    pub forwarded: u32,
    /// Groups of up to this many people tell who has seen a message, and for
    /// how long they do.
    pub seen_by_members: u32,
    pub seen_by_window: u32,
    /// For how long the other side of a private chat can tell when it read a
    /// message, and how many people a supergroup takes. Known only from the
    /// server.
    pub read_date_window: Option<u32>,
    pub supergroup_members: Option<u32>,
    pub group_members: u32,
    /// How often to say again that one is here, and after how long without a
    /// touch one no longer is.
    pub online_every: Duration,
    pub idle_after: Duration,
}

fn numbers(json: &tl::enums::Jsonvalue) -> HashMap<String, f64> {
    let tl::enums::Jsonvalue::JsonObject(object) = json else { return HashMap::new() };
    let number = |v: &tl::enums::JsonobjectValue| {
        let tl::enums::JsonobjectValue::JsonObjectValue(v) = v;
        match &v.value {
            tl::enums::Jsonvalue::JsonNumber(n) => Some((v.key.clone(), n.value)),
            _ => None,
        }
    };
    object.value.iter().filter_map(number).collect()
}

/// The number of a user, which comes as text: some are too long for a number
/// of that language.
fn user_number(json: &tl::enums::Jsonvalue, name: &str) -> Option<i64> {
    use tl::enums::{JsonobjectValue::JsonObjectValue as Pair, Jsonvalue as J};
    let J::JsonObject(object) = json else { return None };
    object.value.iter().find_map(|Pair(pair)| match &pair.value {
        J::JsonString(text) if pair.key == name => text.value.parse().ok(),
        J::JsonNumber(number) if pair.key == name => Some(number.value as i64),
        _ => None,
    })
}

/// A span as the server tells it. Its largest number stands for "always".
fn window(seconds: i32) -> Option<u32> {
    u32::try_from(seconds).ok().filter(|s| *s < i32::MAX as u32)
}

impl Config {
    fn new(fixed: Option<tl::enums::Config>, loose: Option<&tl::enums::Jsonvalue>) -> Self {
        let fixed = fixed.map(|tl::enums::Config::Config(c)| c);
        let spam_filter = loose.and_then(|json| user_number(json, "telegram_antispam_user_id"));
        Config { fixed, loose: loose.map(numbers).unwrap_or_default(), spam_filter }
    }

    /// What the server said last, as it is kept.
    pub fn load(store: &SideStore) -> Self {
        let kept = |key| check("reading the server's settings", store.answer(key));
        let fixed = kept(FIXED).and_then(|b| tl::enums::Config::from_bytes(&b).ok());
        let loose = kept(LOOSE).and_then(|b| tl::enums::Jsonvalue::from_bytes(&b).ok());
        Config::new(fixed, loose.as_ref())
    }

    /// Whether the server has said anything yet.
    pub fn is_known(&self) -> bool {
        self.fixed.is_some()
    }

    /// Whether this is who takes spam out of groups for Telegram.
    pub fn is_spam_filter(&self, user: i64) -> bool {
        self.spam_filter == Some(user)
    }

    fn number(&self, name: &str) -> Option<u32> {
        self.loose.get(name).filter(|n| **n >= 1.0 && **n < f64::from(i32::MAX)).map(|n| *n as u32)
    }

    pub fn pick(&self, premium: bool) -> Allowed {
        let two = |name: &str, plain: u32, subscribed: u32| {
            let (kind, otherwise) = if premium { ("premium", subscribed) } else { ("default", plain) };
            self.number(&format!("{name}_{kind}")).unwrap_or(otherwise)
        };
        let one = |name: &str, otherwise| self.number(name).unwrap_or(otherwise);
        let fixed = |field: fn(&tl::types::Config) -> i32, otherwise| {
            self.fixed.as_ref().map(field).filter(|n| *n > 0).unwrap_or(otherwise)
        };
        let length = |field, otherwise: u32| fixed(field, otherwise as i32).unsigned_abs();
        let time = |field, otherwise| Duration::from_millis(fixed(field, otherwise).max(1000) as u64);
        Allowed {
            text: two("message_length_limit", length(|c| c.message_length_max, 4096), 8192),
            caption: two("caption_length_limit", length(|c| c.caption_length_max, 1024), 2048),
            file: u64::from(two("upload_max_fileparts", 4000, 8000)) * PART,
            edit_window: window(fixed(|c| c.edit_time_limit, TWO_DAYS)),
            delete_window: window(fixed(|c| c.revoke_time_limit, TWO_DAYS)),
            delete_window_private: window(fixed(|c| c.revoke_pm_time_limit, TWO_DAYS)),
            delete_theirs: self.fixed.as_ref().is_some_and(|c| c.revoke_pm_inbox),
            pinned_chats: two("dialogs_pinned_limit", 5, 10),
            pinned_in_folder: two("dialogs_folder_pinned_limit", 100, 200),
            pinned_topics: one("topics_pinned_limit", 5),
            folders: two("dialog_filters_limit", 10, 30),
            chats_in_folder: two("dialog_filters_chats_limit", 100, 200),
            channels: two("channels_limit", 500, 1000),
            favorite_stickers: two("stickers_faved_limit", 5, 10),
            gifs: two("saved_gifs_limit", 200, 400),
            reactions_each: two("reactions_user_max", 1, 3),
            reaction_kinds: one("reactions_uniq_max", 11),
            poll_answers: one("poll_answers_max", 12),
            quote: one("quote_length_max", 1024),
            forwarded: length(|c| c.forwarded_count_max, 100),
            seen_by_members: one("chat_read_mark_size_threshold", 100),
            seen_by_window: one("chat_read_mark_expire_period", 7 * 24 * 3600),
            read_date_window: self.number("pm_read_date_expire_period"),
            supergroup_members: Some(length(|c| c.megagroup_size_max, 0)).filter(|n| *n > 0),
            group_members: length(|c| c.chat_size_max, 200),
            online_every: time(|c| c.online_update_period_ms, 120_000),
            idle_after: time(|c| c.offline_idle_timeout_ms, 30_000),
        }
    }
}

impl Allowed {
    /// How many chats something can be forwarded to at once and how long names
    /// and descriptions of groups may be is not among what the server says.
    pub fn of_account(&self) -> AccountLimits {
        AccountLimits {
            pinned_chats: Some(self.pinned_chats),
            folders: Some(self.folders),
            file: Some(self.file),
            favorite_stickers: Some(self.favorite_stickers),
            gifs: Some(self.gifs),
            ..AccountLimits::default()
        }
    }
}

/// Whether what is here is too old to go by.
pub fn is_old(shared: &Shared) -> bool {
    let asked = check("reading the server's settings", shared.store.number(ASKED)).unwrap_or(0);
    !(0..GOOD_FOR).contains(&(now_ms() - asked))
}

/// Notes that the server has changed its mind, and has it asked again.
pub fn changed(shared: &Shared) {
    check("saving the server's settings", shared.store.set_number(ASKED, 0));
    shared.errand(Errand::Config);
}

/// Asks the server, unless it has just been asked.
pub async fn fetch(shared: &Arc<Shared>, link: &Link) -> Result<()> {
    if !is_old(shared) {
        return Ok(());
    }
    let fixed = link.call(&tl::functions::help::GetConfig {}).await.map_err(explain)?;
    let known = shared.store.answer(LOOSE)?.is_some();
    let hash = shared.store.number(LOOSE_HASH)?.filter(|_| known).unwrap_or(0) as i32;
    let loose = link.call(&tl::functions::help::GetAppConfig { hash }).await.map_err(explain)?;
    keep(shared, &fixed, &loose)
}

/// Stores what the server said, and has the chats and the account show it.
fn keep(shared: &Arc<Shared>, fixed: &tl::enums::Config, loose: &tl::enums::help::AppConfig) -> Result<()> {
    shared.store.set_answer(FIXED, &fixed.to_bytes())?;
    if let tl::enums::help::AppConfig::Config(c) = loose {
        shared.store.set_answer(LOOSE, &c.config.to_bytes())?;
        shared.store.set_number(LOOSE_HASH, c.hash.into())?;
    }
    shared.store.set_number(ASKED, now_ms())?;
    shared.set_config(Config::load(&shared.store));
    Ok(())
}

#[cfg(test)]
impl Config {
    /// One in which only this is said.
    pub fn with_spam_filter(user: i64) -> Self {
        Config { spam_filter: Some(user), ..Config::new(None, None) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{bench, supergroup};

    fn json(numbers: &[(&str, f64)]) -> tl::enums::Jsonvalue {
        let value = |(key, value): &(&str, f64)| {
            let value = tl::types::JsonNumber { value: *value }.into();
            tl::types::JsonObjectValue { key: key.to_string(), value }.into()
        };
        tl::types::JsonObject { value: numbers.iter().map(value).collect() }.into()
    }

    /// The server's fixed part with nothing said but this.
    pub fn fixed(change: impl FnOnce(&mut tl::types::Config)) -> tl::enums::Config {
        // No flags, a false, an empty list and nothing but zeros around them.
        let no = 0xbc799737u32.to_le_bytes();
        let list = 0x1cb5c415u32.to_le_bytes();
        let bytes = [&[0; 12][..], &no, &[0; 4], &list, &[0; 200]].concat();
        let mut c = tl::types::Config::from_bytes(&bytes).unwrap();
        change(&mut c);
        c.into()
    }

    #[test]
    fn fallbacks_apply_to_an_empty_config() {
        let nothing = Config::default();
        assert!(!nothing.is_known());
        let expected = Allowed {
            text: 4096,
            caption: 1024,
            file: 2000 << 20,
            edit_window: Some(172_800),
            delete_window: Some(172_800),
            delete_window_private: Some(172_800),
            delete_theirs: false,
            pinned_chats: 5,
            pinned_in_folder: 100,
            pinned_topics: 5,
            folders: 10,
            chats_in_folder: 100,
            channels: 500,
            favorite_stickers: 5,
            gifs: 200,
            reactions_each: 1,
            reaction_kinds: 11,
            poll_answers: 12,
            quote: 1024,
            forwarded: 100,
            seen_by_members: 100,
            seen_by_window: 604_800,
            read_date_window: None,
            supergroup_members: None,
            group_members: 200,
            online_every: Duration::from_secs(120),
            idle_after: Duration::from_secs(30),
        };
        assert_eq!(nothing.pick(false), expected);
        // An answer that says nothing changes none of them.
        assert_eq!(Config::new(Some(fixed(|_| {})), Some(&json(&[]))).pick(false), expected);
        assert_eq!(Config::new(None, Some(&tl::enums::Jsonvalue::JsonNull)).pick(false), expected);
    }

    #[test]
    fn premium_picks_the_second_number() {
        let more = Config::default().pick(true);
        assert_eq!((more.text, more.caption, more.file), (8192, 2048, 4000 << 20));
        assert_eq!((more.pinned_chats, more.folders, more.reactions_each), (10, 30, 3));
        assert_eq!((more.pinned_in_folder, more.chats_in_folder, more.channels), (200, 200, 1000));
        let said = json(&[("dialogs_pinned_limit_default", 7.0), ("dialogs_pinned_limit_premium", 21.0)]);
        let config = Config::new(None, Some(&said));
        assert_eq!((config.pick(false).pinned_chats, config.pick(true).pinned_chats), (7, 21));
    }

    #[test]
    fn limits_come_from_the_config() {
        let said = json(&[
            ("dialogs_pinned_limit_default", 6.0),
            ("dialog_filters_limit_default", 12.0),
            ("upload_max_fileparts_default", 100.0),
            ("stickers_faved_limit_default", 8.0),
            ("saved_gifs_limit_default", 300.0),
            ("poll_answers_max", 10.0),
            ("quote_length_max", 512.0),
            ("pm_read_date_expire_period", 3600.0),
            // Nonsense, which counts as silence.
            ("reactions_user_max_default", -1.0),
        ]);
        let config = Config::new(
            Some(fixed(|c| {
                (c.edit_time_limit, c.revoke_time_limit, c.revoke_pm_time_limit) = (3600, 7200, i32::MAX);
                (c.revoke_pm_inbox, c.message_length_max, c.online_update_period_ms) = (true, 5000, 60_000);
                (c.megagroup_size_max, c.forwarded_count_max, c.offline_idle_timeout_ms) = (200_000, 50, 5000);
            })),
            Some(&said),
        );
        let allowed = config.pick(false);
        assert_eq!((allowed.edit_window, allowed.delete_window), (Some(3600), Some(7200)));
        // No end.
        assert_eq!((allowed.delete_window_private, allowed.delete_theirs), (None, true));
        assert_eq!((allowed.text, allowed.poll_answers, allowed.reactions_each), (5000, 10, 1));
        assert_eq!((allowed.online_every, allowed.idle_after), (Duration::from_secs(60), Duration::from_secs(5)));
        assert_eq!((allowed.quote, allowed.read_date_window), (512, Some(3600)));
        assert_eq!((allowed.supergroup_members, allowed.forwarded), (Some(200_000), 50));
        let expected = AccountLimits {
            pinned_chats: Some(6),
            folders: Some(12),
            file: Some(100 * 512 * 1024),
            favorite_stickers: Some(8),
            gifs: Some(300),
            ..AccountLimits::default()
        };
        assert_eq!(allowed.of_account(), expected);
    }

    #[tokio::test]
    async fn a_new_config_reaches_the_chats_and_outlives_a_restart() {
        let b = bench("config");
        let chat = crate::peers::channel(9);
        b.shared.store.set_marked(chat, false).unwrap();
        b.shared.update_chat(chat, |_| {});
        let text = || b.shared.host.get_chat("", &chat.to_string()).unwrap().limits.and_then(|l| l.text);
        assert_eq!((text(), is_old(&b.shared)), (None, true));
        let answer = |numbers| tl::types::help::AppConfig { hash: 77, config: json(numbers) }.into();
        keep(&b.shared, &fixed(|_| {}), &answer(&[("message_length_limit_default", 4000.0)])).unwrap();
        assert_eq!((text(), is_old(&b.shared)), (Some(4000), false));
        // The same numbers as before: the server sends none.
        keep(&b.shared, &fixed(|c| c.edit_time_limit = 60), &tl::enums::help::AppConfig::NotModified).unwrap();
        assert_eq!(text(), Some(4000));
        let again = Config::load(&b.shared.store).pick(false);
        assert_eq!((again.text, again.edit_window), (4000, Some(60)));
        changed(&b.shared);
        assert!(is_old(&b.shared));
        b.shared.learn(&[], &[supergroup(9, "Trip").into()]);
        assert_eq!(text(), Some(4000));
    }
}
