//! The pages that are little more than switches: General, Notifications and
//! Privacy.

use adw::prelude::*;
use serde_json::{Value, json};

use super::rows::{Page, Row};
use super::{Choices, Dialog};
use crate::i18n::tr;
use crate::network;

/// Which messages of groups notify.
fn group_choices(_: &Value) -> Choices {
    vec![
        (json!("all"), tr("Every message").to_string()),
        (json!("mentions"), tr("Only mentions and replies").to_string()),
        (json!("none"), tr("No group").to_string()),
    ]
}

/// A page to put groups in.
pub fn empty(page: Page) -> adw::PreferencesPage {
    let sheet = adw::PreferencesPage::new();
    sheet.set_title(page.title());
    sheet.set_icon_name(Some(page.icon()));
    sheet
}

impl Dialog {
    pub(super) fn general(&self) -> adw::PreferencesPage {
        let page = empty(Page::General);
        let background = self.group(tr("Background"), &[Row::Background, Row::Autostart]);
        let stays = tr("Stay connected with the window closed");
        background.add(&self.switch(Row::Background, stays, tr("Needed to be notified of new messages")));
        background.add(&self.switch(Row::Autostart, tr("Start when the session starts"), ""));
        page.add(&background);
        page
    }

    pub(super) fn notifications(&self) -> adw::PreferencesPage {
        let page = empty(Page::Notifications);
        let all = self.group("", &[Row::Notify]);
        all.add(&self.switch(Row::Notify, tr("Notify new messages"), ""));
        all.add(&self.switch(Row::Preview, tr("Show the message text"), ""));
        let calls_ring = tr("For messages. Calls ring unless \"Incoming calls\" is off");
        all.add(&self.switch(Row::Sound, tr("Sound and vibration"), calls_ring));
        all.add(&self.choice(Row::Groups, tr("Groups"), group_choices));
        all.add(&self.switch(Row::Calls, tr("Incoming calls"), ""));
        page.add(&all);
        page.add(&self.notifying_accounts());
        page
    }

    /// A switch for each account. The page is built again when there are
    /// others.
    fn notifying_accounts(&self) -> adw::PreferencesGroup {
        let accounts = self.accounts.borrow();
        let rows: Vec<Row> = accounts.iter().map(|a| Row::Notifies(a.id.clone())).collect();
        let group = self.group(tr("Accounts"), &rows);
        for (account, row) in accounts.iter().zip(rows) {
            let name = format!("{} · {}", network::account_name(account), account.label);
            group.add(&self.switch(row, &name, ""));
        }
        group
    }

    pub(super) fn privacy(&self) -> adw::PreferencesPage {
        let page = empty(Page::Privacy);
        let rows = [Row::ReadReceipts, Row::Typing, Row::Played, Row::Online];
        let others = self.group(tr("What others see"), &rows);
        let [read, typing, played, online] = rows;
        others.add(&self.switch(read, tr("Read receipts"), ""));
        others.add(&self.switch(typing, tr("Typing and recording"), ""));
        others.add(&self.switch(played, tr("That I listened to a voice message"), ""));
        let silent = tr("When off, WhatsApp may also stop telling you when others are typing");
        others.add(&self.switch(online, tr("Online while I use Confluence"), silent));
        page.add(&others);
        page
    }
}
