//! Which pages and rows there are, by what the service can do and what is set.
//! A row the service has no use for is not there. One that waits for another
//! row is there, greyed, and says what it waits for.

use confluence_core::ipc::feature;
use confluence_core::model::{Account, AccountState, Protocol, Settings, StorageUsage};
use serde_json::Value;

use super::keeper::{Path, value_at};
use crate::i18n::tr;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    General,
    Notifications,
    Media,
    Storage,
    Privacy,
    Appearance,
    Accounts,
}

impl Page {
    /// In the order of the index.
    pub const ALL: [Page; 7] =
        [Page::General, Page::Notifications, Page::Media, Page::Storage, Page::Privacy, Page::Appearance, Page::Accounts];

    /// What the action `app.settings-page` calls it.
    pub fn id(self) -> &'static str {
        match self {
            Page::General => "general",
            Page::Notifications => "notifications",
            Page::Media => "media",
            Page::Storage => "storage",
            Page::Privacy => "privacy",
            Page::Appearance => "appearance",
            Page::Accounts => "accounts",
        }
    }

    pub fn by_id(id: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|page| page.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::General => tr("General"),
            Page::Notifications => tr("Notifications"),
            Page::Media => tr("Media"),
            Page::Storage => tr("Storage"),
            Page::Privacy => tr("Privacy"),
            Page::Appearance => tr("Appearance"),
            Page::Accounts => tr("Accounts"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Page::General => "preferences-system-symbolic",
            Page::Notifications => "preferences-system-notifications-symbolic",
            Page::Media => "folder-download-symbolic",
            Page::Storage => "drive-harddisk-symbolic",
            Page::Privacy => "preferences-system-privacy-symbolic",
            Page::Appearance => "applications-graphics-symbolic",
            Page::Accounts => "system-users-symbolic",
        }
    }
}

/// The connection a rule for downloads is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Net {
    Unmetered,
    Metered,
}

/// What a rule for downloads says, one control each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Images,
    Voice,
    Audio,
    Video,
    Files,
    Largest,
    Direct,
    Groups,
    Channels,
}

impl Part {
    pub const ALL: [Part; 9] = [
        Part::Images,
        Part::Voice,
        Part::Audio,
        Part::Video,
        Part::Files,
        Part::Largest,
        Part::Direct,
        Part::Groups,
        Part::Channels,
    ];
}

/// The kinds of files that leave by their age.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Aged {
    Images,
    Videos,
    Voice,
    Files,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Row {
    Background,
    Autostart,
    /// The camera that video calls start with.
    Camera,
    /// Whether Enter sends what is written.
    EnterSends,
    Notify,
    Preview,
    Sound,
    Groups,
    Calls,
    /// Whether one account notifies.
    Notifies(String),
    /// A rule for downloads, and what is in it.
    Downloads(Net),
    Rule(Net, Part),
    ContinueNext,
    Converter,
    ImportStickers,
    SyncStickers,
    Usage,
    Clear,
    Keep(Aged),
    IncludeSent,
    Ceiling,
    Conversations,
    ReadReceipts,
    Typing,
    Played,
    Online,
    /// Whether links show what they lead to.
    LinkPreviews,
    /// The look, which this program keeps by itself.
    Look,
    Account(String),
    /// Whether one account is connected, or paused.
    Connected(String),
    AddAccount,
    /// On the page of one account.
    Bridges,
    LinkAgain,
    Reconnect,
    Unlock,
    Remove,
}

impl Row {
    /// Where its setting is, for a row that is one.
    pub fn path(&self) -> Path {
        let net = |net: &Net| if *net == Net::Metered { "metered" } else { "unmetered" };
        let parts: Vec<&str> = match self {
            Row::Background => vec!["service", "background"],
            Row::Autostart => vec!["service", "autostart"],
            Row::Camera => vec!["calls", "camera"],
            Row::EnterSends => vec!["composer", "enter_sends"],
            Row::Notify => vec!["notifications", "enabled"],
            Row::Preview => vec!["notifications", "preview"],
            Row::Sound => vec!["notifications", "sound"],
            Row::Groups => vec!["notifications", "groups"],
            Row::Calls => vec!["notifications", "calls"],
            Row::Notifies(account) => vec!["notifications", "accounts", account],
            Row::Rule(on, part) => {
                let part = match part {
                    Part::Images => "images",
                    Part::Voice => "voice",
                    Part::Audio => "audio",
                    Part::Video => "video",
                    Part::Files => "files",
                    Part::Largest => "max_mb",
                    Part::Direct => "direct",
                    Part::Groups => "groups",
                    Part::Channels => "channels",
                };
                vec!["auto_download", net(on), part]
            }
            Row::ContinueNext => vec!["playback", "continue_next"],
            Row::ImportStickers => vec!["stickers", "import"],
            Row::Keep(Aged::Images) => vec!["storage", "images_days"],
            Row::Keep(Aged::Videos) => vec!["storage", "videos_days"],
            Row::Keep(Aged::Voice) => vec!["storage", "voice_days"],
            Row::Keep(Aged::Files) => vec!["storage", "files_days"],
            Row::IncludeSent => vec!["storage", "include_sent"],
            Row::Ceiling => vec!["storage", "max_mb"],
            Row::ReadReceipts => vec!["privacy", "read_receipts"],
            Row::Typing => vec!["privacy", "typing"],
            Row::Played => vec!["privacy", "played"],
            Row::Online => vec!["privacy", "online"],
            Row::LinkPreviews => vec!["privacy", "link_previews"],
            Row::Connected(account) => vec!["accounts", "connect", account],
            _ => Vec::new(),
        };
        parts.into_iter().map(str::to_string).collect()
    }

    /// What it is set to. An account nobody touched has everything on.
    pub fn value(&self, settings: &Value) -> Value {
        value_at(settings, &self.path()).cloned().unwrap_or(Value::Bool(true))
    }
}

/// A row as it is now.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Line {
    pub row: Row,
    /// What it says under its title instead of the usual.
    pub note: Option<&'static str>,
    /// It cannot be used, and the note says why.
    pub greyed: bool,
}

impl Line {
    fn plain(row: Row) -> Line {
        Line { row, note: None, greyed: false }
    }

    /// Waits for `reason` to be over, when there is one.
    fn unless(row: Row, reason: Option<&'static str>) -> Line {
        Line { row, note: reason, greyed: reason.is_some() }
    }
}

/// Everything that decides which rows there are.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    /// What the service can do. Nothing while there is none.
    pub features: Option<&'a [String]>,
    /// Nothing until the service told them.
    pub settings: Option<&'a Settings>,
    pub accounts: &'a [Account],
    pub usage: Option<&'a StorageUsage>,
    /// How many there are. Nothing until they were looked for.
    pub cameras: Option<usize>,
    /// Shows also the rows that need an account of another network. For
    /// tests.
    pub every_row: bool,
}

/// What a page holds.
#[derive(Clone, PartialEq, Debug)]
pub enum Sheet {
    /// Nobody answers as the service.
    Away,
    /// The service is of a version without settings.
    Older,
    /// The settings are on their way.
    Waiting,
    Rows(Vec<Line>),
}

impl Facts<'_> {
    fn has(&self, name: &str) -> bool {
        self.features.is_some_and(|features| features.iter().any(|f| f == name))
    }

    fn has_account_of(&self, protocol: Protocol) -> bool {
        self.accounts.iter().any(|a| a.protocol == protocol)
    }

    pub fn sheet(&self, page: Page) -> Sheet {
        if page == Page::Appearance {
            return Sheet::Rows(vec![Line::plain(Row::Look)]);
        }
        match self.settings {
            _ if self.features.is_none() => Sheet::Away,
            _ if !self.has(feature::SETTINGS) => Sheet::Older,
            None => Sheet::Waiting,
            Some(settings) => Sheet::Rows(match page {
                Page::General => self.general(settings),
                Page::Notifications => self.notifications(settings),
                Page::Media => self.media(),
                Page::Storage => self.storage(),
                Page::Privacy => self.privacy(),
                Page::Appearance => Vec::new(),
                Page::Accounts => self.accounts(),
            }),
        }
    }

    /// The pages of the index: those with something in them.
    pub fn pages(&self) -> Vec<Page> {
        Page::ALL.into_iter().filter(|page| self.sheet(*page) != Sheet::Rows(Vec::new())).collect()
    }

    fn general(&self, settings: &Settings) -> Vec<Line> {
        let mut lines = Vec::new();
        if self.has(feature::SWITCHES) {
            let ends = (!settings.service.background).then(|| tr("Needs \"Stay connected with the window closed\""));
            lines.extend([Line::plain(Row::Background), Line::unless(Row::Autostart, ends)]);
        }
        // This program sees to both by itself, and the service only keeps them.
        lines.push(Line::unless(Row::Camera, (self.cameras == Some(0)).then(|| tr("No camera found"))));
        lines.push(Line::plain(Row::EnterSends));
        lines
    }

    fn notifications(&self, settings: &Settings) -> Vec<Line> {
        if !self.has(feature::SWITCHES) {
            return Vec::new();
        }
        let off = (!settings.notifications.enabled).then(|| tr("Message notifications are off"));
        let ends = (!settings.service.background).then(|| tr("Only while the window is open"));
        let mut lines = vec![Line { row: Row::Notify, note: ends, greyed: false }];
        lines.extend([Row::Preview, Row::Sound, Row::Groups].map(|row| Line::unless(row, off)));
        lines.push(Line::plain(Row::Calls));
        // With one account the switch of all of them does.
        if self.accounts.len() > 1 {
            lines.extend(self.accounts.iter().map(|a| notifies(a, settings)));
        }
        lines
    }

    fn media(&self) -> Vec<Line> {
        let mut rows = Vec::new();
        for net in [Net::Unmetered, Net::Metered] {
            rows.push(Row::Downloads(net));
            rows.extend(Part::ALL.map(|part| Row::Rule(net, part)));
        }
        rows.extend([Row::ContinueNext, Row::Converter]);
        rows.extend(self.has(feature::SWITCHES).then_some(Row::ImportStickers));
        rows.push(Row::SyncStickers);
        rows.into_iter().map(Line::plain).collect()
    }

    fn storage(&self) -> Vec<Line> {
        if !self.has(feature::STORAGE) {
            return Vec::new();
        }
        let nothing = self.usage.is_some_and(|usage| !usage.items.iter().any(|item| item.clearable && item.files > 0));
        let mut lines = vec![Line::plain(Row::Usage), Line::unless(Row::Clear, nothing.then(|| tr("Nothing to clear")))];
        lines.extend([Aged::Images, Aged::Videos, Aged::Voice, Aged::Files].map(|aged| Line::plain(Row::Keep(aged))));
        lines.extend([Row::IncludeSent, Row::Ceiling].map(Line::plain));
        if self.usage.is_some_and(|usage| !usage.chats.is_empty()) {
            lines.push(Line::plain(Row::Conversations));
        }
        lines
    }

    fn privacy(&self) -> Vec<Line> {
        // Its terms ask for these two of whoever connects with a program of
        // another maker.
        let telegram = self.has_account_of(Protocol::Telegram);
        let line = |row, note| Line { row, note: telegram.then_some(note), greyed: false };
        let mut lines = vec![
            line(Row::ReadReceipts, tr("Telegram's terms ask apps to send them")),
            line(Row::Typing, tr("Telegram's terms ask apps to show it")),
        ];
        lines.extend(self.has(feature::PLAYED).then(|| Line::plain(Row::Played)));
        // The only network that tells it apart.
        if self.has(feature::SWITCHES) && (self.every_row || self.has_account_of(Protocol::Whatsapp)) {
            lines.push(Line::plain(Row::Online));
        }
        lines.extend(self.has(feature::LINK_PREVIEWS).then(|| Line::plain(Row::LinkPreviews)));
        lines
    }

    fn accounts(&self) -> Vec<Line> {
        let mut lines = Vec::new();
        for account in self.accounts {
            lines.push(Line::plain(Row::Account(account.id.clone())));
            lines.extend(self.has(feature::SWITCHES).then(|| Line::plain(Row::Connected(account.id.clone()))));
        }
        lines.push(Line::plain(Row::AddAccount));
        lines
    }

    /// What the page of one account holds.
    pub fn account(&self, id: &str) -> Vec<Line> {
        let (Some(account), Some(settings)) = (self.accounts.iter().find(|a| a.id == id), self.settings) else { return Vec::new() };
        let switches = self.has(feature::SWITCHES);
        let paused = (switches && !settings.connects(id)).then(|| tr("The account is paused"));
        let failed = matches!(account.state, AccountState::NeedsLogin | AccountState::Error { .. });
        let mut lines = Vec::new();
        lines.extend(failed.then(|| Line::plain(Row::LinkAgain)));
        lines.extend((!account.bridges.is_empty()).then(|| Line::plain(Row::Bridges)));
        lines.extend(switches.then(|| Line::unless(Row::Reconnect, paused)));
        lines.extend(account.needs_verification.then(|| Line::plain(Row::Unlock)));
        lines.extend(switches.then(|| notifies(account, settings)));
        lines.push(Line::plain(Row::Remove));
        lines
    }
}

/// The switch of an account's notifications, on two pages.
fn notifies(account: &Account, settings: &Settings) -> Line {
    let reason = if !settings.notifications.enabled {
        Some(tr("Message notifications are off"))
    } else if !settings.connects(&account.id) {
        Some(tr("The account is paused"))
    } else {
        None
    };
    Line::unless(Row::Notifies(account.id.clone()), reason)
}

#[cfg(test)]
mod tests {
    use confluence_core::model::{BridgeState, ChatStorage, StorageClass, StorageItem};
    use serde_json::json;

    use super::*;
    use crate::network::tests::account;

    const EVERY: [&str; 5] = [feature::SETTINGS, feature::STORAGE, feature::PLAYED, feature::SWITCHES, feature::LINK_PREVIEWS];

    /// The rows of a page.
    fn lines(page: Page, names: &[&str], settings: &Settings, accounts: &[Account]) -> Vec<Line> {
        let features: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let facts = Facts { features: Some(&features), settings: Some(settings), accounts, usage: None, cameras: None, every_row: false };
        match facts.sheet(page) {
            Sheet::Rows(lines) => lines,
            other => panic!("{page:?}: {other:?}"),
        }
    }

    fn rows(lines: &[Line]) -> Vec<Row> {
        lines.iter().map(|line| line.row.clone()).collect()
    }

    fn line(lines: &[Line], row: Row) -> Line {
        lines.iter().find(|line| line.row == row).cloned().unwrap_or_else(|| panic!("{row:?} is not there"))
    }

    fn two() -> Vec<Account> {
        vec![account("matrix-1", Protocol::Matrix), account("telegram-1", Protocol::Telegram)]
    }

    #[test]
    fn a_page_has_an_id() {
        let ids = Page::ALL.map(Page::id);
        assert_eq!(ids, ["general", "notifications", "media", "storage", "privacy", "appearance", "accounts"]);
        for page in Page::ALL {
            assert_eq!(Page::by_id(page.id()), Some(page));
        }
        assert_eq!(Page::by_id(""), None);
        assert_eq!(Page::by_id("about"), None);
    }

    #[test]
    fn a_service_without_settings_gets_only_the_page_about_it() {
        let (settings, accounts) = (Settings::default(), two());
        let features: Vec<String> = [feature::TRANSFERS, feature::STORAGE].map(String::from).to_vec();
        // Whatever is known from the one before it.
        let older = Facts { features: Some(&features), settings: Some(&settings), accounts: &accounts, usage: None, cameras: None, every_row: true };
        for page in Page::ALL.into_iter().filter(|page| *page != Page::Appearance) {
            assert_eq!(older.sheet(page), Sheet::Older, "{page:?}");
            // Nor is one that is not there taken for an older one.
            assert_eq!(Facts { features: None, ..older }.sheet(page), Sheet::Away, "{page:?}");
        }
        assert_eq!(older.sheet(Page::Appearance), Sheet::Rows(vec![Line::plain(Row::Look)]));
        assert_eq!(older.pages(), Page::ALL);
        let features = EVERY.map(String::from);
        assert_eq!(Facts { features: Some(&features), settings: None, ..older }.sheet(Page::Media), Sheet::Waiting);
    }

    #[test]
    fn a_service_without_switches_has_none_of_their_rows() {
        let (settings, accounts) = (Settings::default(), [two(), vec![account("whatsapp-1", Protocol::Whatsapp)]].concat());
        let names = &EVERY[..3];
        let features: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let facts = Facts { features: Some(&features), settings: Some(&settings), accounts: &accounts, usage: None, cameras: None, every_row: true };
        assert_eq!(facts.pages(), [Page::General, Page::Media, Page::Storage, Page::Privacy, Page::Appearance, Page::Accounts]);
        assert_eq!(rows(&lines(Page::General, names, &settings, &accounts)), [Row::Camera, Row::EnterSends]);
        assert!(!rows(&lines(Page::Media, names, &settings, &accounts)).contains(&Row::ImportStickers));
        assert_eq!(rows(&lines(Page::Privacy, names, &settings, &accounts)), [Row::ReadReceipts, Row::Typing, Row::Played]);
        let ids = ["matrix-1", "telegram-1", "whatsapp-1"].map(|id| Row::Account(id.into()));
        assert_eq!(rows(&lines(Page::Accounts, names, &settings, &accounts)), [&ids[..], &[Row::AddAccount]].concat());
        assert_eq!(rows(&facts.account("matrix-1")), [Row::Remove]);
        // Nor of the other two, that have rows of their own.
        assert!(lines(Page::Storage, &[feature::SETTINGS], &settings, &accounts).is_empty());
        assert_eq!(rows(&lines(Page::Privacy, &[feature::SETTINGS], &settings, &accounts)), [Row::ReadReceipts, Row::Typing]);
    }

    #[test]
    fn every_page_has_its_rows_in_order() {
        let (settings, accounts) = (Settings::default(), two());
        let of = |page| rows(&lines(page, &EVERY, &settings, &accounts));
        assert_eq!(of(Page::General), [Row::Background, Row::Autostart, Row::Camera, Row::EnterSends]);
        assert_eq!(Row::EnterSends.value(&json!(settings)), json!("auto"));
        let (first, second) = (Row::Notifies("matrix-1".into()), Row::Notifies("telegram-1".into()));
        assert_eq!(of(Page::Notifications), [Row::Notify, Row::Preview, Row::Sound, Row::Groups, Row::Calls, first, second]);
        // One account needs no switch of its own.
        assert_eq!(lines(Page::Notifications, &EVERY, &settings, &accounts[..1]).len(), 5);
        let media = of(Page::Media);
        assert_eq!(media[0], Row::Downloads(Net::Unmetered));
        assert_eq!(media[1..10], Part::ALL.map(|part| Row::Rule(Net::Unmetered, part)));
        assert_eq!(media[10], Row::Downloads(Net::Metered));
        assert_eq!(media[20..], [Row::ContinueNext, Row::Converter, Row::ImportStickers, Row::SyncStickers]);
        let storage = of(Page::Storage);
        let kept = [Aged::Images, Aged::Videos, Aged::Voice, Aged::Files].map(Row::Keep);
        assert_eq!(storage, [&[Row::Usage, Row::Clear][..], &kept, &[Row::IncludeSent, Row::Ceiling]].concat());
        assert_eq!(of(Page::Privacy), [Row::ReadReceipts, Row::Typing, Row::Played, Row::LinkPreviews]);
        // It is off until the user wants it.
        assert_eq!(Row::LinkPreviews.value(&json!(settings)), json!(false));
        let ids = accounts.iter().flat_map(|a| [Row::Account(a.id.clone()), Row::Connected(a.id.clone())]);
        assert_eq!(of(Page::Accounts), ids.chain([Row::AddAccount]).collect::<Vec<_>>());
    }

    #[test]
    fn what_waits_for_another_row_is_greyed_and_says_so() {
        let accounts = two();
        let grey = |lines: &[Line], row: Row, reason: &'static str| {
            assert_eq!(line(lines, row.clone()), Line { row, note: Some(reason), greyed: true });
        };
        let mut settings = Settings::default();
        assert!(Page::ALL.iter().all(|page| lines(*page, &EVERY, &settings, &accounts).iter().all(|line| !line.greyed)));

        settings.notifications.enabled = false;
        let off = lines(Page::Notifications, &EVERY, &settings, &accounts);
        for row in [Row::Preview, Row::Sound, Row::Groups, Row::Notifies("matrix-1".into()), Row::Notifies("telegram-1".into())] {
            grey(&off, row, tr("Message notifications are off"));
        }
        // Turned on again where it was turned off, and calls are another matter.
        assert_eq!(line(&off, Row::Notify), Line::plain(Row::Notify));
        assert_eq!(line(&off, Row::Calls), Line::plain(Row::Calls));

        settings.notifications.enabled = true;
        settings.service.background = false;
        let ends = lines(Page::Notifications, &EVERY, &settings, &accounts);
        let note = Some(tr("Only while the window is open"));
        assert_eq!(line(&ends, Row::Notify), Line { row: Row::Notify, note, greyed: false });
        assert_eq!(line(&ends, Row::Sound), Line::plain(Row::Sound));
        let general = lines(Page::General, &EVERY, &settings, &accounts);
        grey(&general, Row::Autostart, tr("Needs \"Stay connected with the window closed\""));
        assert_eq!(line(&general, Row::Background), Line::plain(Row::Background));

        settings.accounts.connect.insert("matrix-1".into(), false);
        let paused = lines(Page::Notifications, &EVERY, &settings, &accounts);
        grey(&paused, Row::Notifies("matrix-1".into()), tr("The account is paused"));
        assert_eq!(line(&paused, Row::Notifies("telegram-1".into())), Line::plain(Row::Notifies("telegram-1".into())));
        let features = EVERY.map(String::from);
        let facts = Facts { features: Some(&features), settings: Some(&settings), accounts: &accounts, usage: None, cameras: None, every_row: false };
        let page = facts.account("matrix-1");
        grey(&page, Row::Reconnect, tr("The account is paused"));
        grey(&page, Row::Notifies("matrix-1".into()), tr("The account is paused"));
        assert!(!line(&facts.account("telegram-1"), Row::Reconnect).greyed);
        // It can be let go on where it was paused.
        assert!(!line(&lines(Page::Accounts, &EVERY, &settings, &accounts), Row::Connected("matrix-1".into())).greyed);
    }

    #[test]
    fn a_network_brings_its_rows_and_lines() {
        let settings = Settings::default();
        let of = |protocol| lines(Page::Privacy, &EVERY, &settings, &[account("a", protocol)]);
        assert!(!rows(&of(Protocol::Matrix)).contains(&Row::Online));
        assert_eq!(line(&of(Protocol::Whatsapp), Row::Online), Line::plain(Row::Online));
        assert_eq!(line(&of(Protocol::Whatsapp), Row::Typing), Line::plain(Row::Typing));
        let telegram = of(Protocol::Telegram);
        assert_eq!(line(&telegram, Row::ReadReceipts).note, Some(tr("Telegram's terms ask apps to send them")));
        assert_eq!(line(&telegram, Row::Typing).note, Some(tr("Telegram's terms ask apps to show it")));
        assert!(telegram.iter().all(|line| !line.greyed), "both can still be turned off");
        let features = EVERY.map(String::from);
        let facts = Facts { features: Some(&features), settings: Some(&settings), accounts: &[], usage: None, cameras: None, every_row: true };
        assert!(matches!(facts.sheet(Page::Privacy), Sheet::Rows(lines) if rows(&lines).contains(&Row::Online)));
    }

    #[test]
    fn an_account_offers_what_helps_it() {
        let settings = Settings::default();
        let features = EVERY.map(String::from);
        let of = |account: Account| {
            let accounts = [account];
            let facts = Facts { features: Some(&features), settings: Some(&settings), accounts: &accounts, usage: None, cameras: None, every_row: false };
            rows(&facts.account("a"))
        };
        let notes = Row::Notifies("a".into());
        let well = account("a", Protocol::Matrix);
        assert_eq!(of(well.clone()), [Row::Reconnect, notes.clone(), Row::Remove]);
        for state in [AccountState::NeedsLogin, AccountState::Error { message: "no route".into() }] {
            let failed = Account { state, ..well.clone() };
            assert_eq!(of(failed), [Row::LinkAgain, Row::Reconnect, notes.clone(), Row::Remove]);
        }
        let bridge = BridgeState { network: "signal".into(), connected: true, ..Default::default() };
        let beeper = Account { bridges: vec![bridge], needs_verification: true, ..well };
        assert_eq!(of(beeper), [Row::Bridges, Row::Reconnect, Row::Unlock, notes, Row::Remove]);
        assert!(Facts { features: Some(&features), settings: Some(&settings), accounts: &[], usage: None, cameras: None, every_row: false }.account("a").is_empty());
    }

    #[test]
    fn the_camera_is_greyed_where_there_is_none() {
        let (settings, features) = (Settings::default(), EVERY.map(String::from));
        let of = |cameras| {
            let facts = Facts { features: Some(&features), settings: Some(&settings), accounts: &[], usage: None, cameras, every_row: false };
            match facts.sheet(Page::General) {
                Sheet::Rows(lines) => line(&lines, Row::Camera),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(of(Some(0)), Line { row: Row::Camera, note: Some(tr("No camera found")), greyed: true });
        assert_eq!(of(Some(1)), Line::plain(Row::Camera));
        // They are being looked for.
        assert_eq!(of(None), Line::plain(Row::Camera));
    }

    #[test]
    fn storage_says_when_there_is_nothing_to_clear() {
        let (settings, features) = (Settings::default(), EVERY.map(String::from));
        let of = |usage: &StorageUsage| {
            let facts =
                Facts { features: Some(&features), settings: Some(&settings), accounts: &[], usage: Some(usage), cameras: None, every_row: false };
            match facts.sheet(Page::Storage) {
                Sheet::Rows(lines) => lines,
                other => panic!("{other:?}"),
            }
        };
        let item = |class, clearable| StorageItem { class, bytes: 5, files: 1, clearable };
        let kept = StorageUsage { items: vec![item(StorageClass::History, false)], ..Default::default() };
        assert_eq!(line(&of(&kept), Row::Clear).note, Some(tr("Nothing to clear")));
        assert!(!rows(&of(&kept)).contains(&Row::Conversations));
        let chat = ChatStorage { account: "a".into(), chat: "c".into(), bytes: 5, files: 1 };
        let some = StorageUsage { items: vec![item(StorageClass::Images, true)], chats: vec![chat], ..Default::default() };
        assert_eq!(line(&of(&some), Row::Clear), Line::plain(Row::Clear));
        assert_eq!(of(&some).last().unwrap().row, Row::Conversations);
    }

    #[test]
    fn every_row_that_is_a_setting_finds_it() {
        let settings = serde_json::to_value(Settings::default()).unwrap();
        let accounts = two();
        let all: Vec<Row> = Page::ALL.iter().flat_map(|page| rows(&lines(*page, &EVERY, &Settings::default(), &accounts))).collect();
        for row in all.iter().chain([&Row::Online]).filter(|row| !row.path().is_empty()) {
            let there = value_at(&settings, &row.path());
            match row {
                // Kept only for those that were touched.
                Row::Notifies(_) | Row::Connected(_) => assert_eq!(there, None),
                row => assert!(there.is_some(), "{row:?}"),
            }
        }
        assert_eq!(Row::Notifies("matrix-1".into()).value(&settings), json!(true));
        assert_eq!(Row::Rule(Net::Metered, Part::Largest).value(&settings), json!(2));
    }
}
