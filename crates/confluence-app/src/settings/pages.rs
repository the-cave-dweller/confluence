//! The pages that are little more than switches: General, Notifications and
//! Privacy.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};

use super::rows::{Page, Row};
use super::{Choices, Dialog};
use crate::cameras::Camera;
use crate::i18n::{tr, trf};
use crate::network;

/// How long the page has to stay on screen before the cameras are looked for:
/// where the index takes its place, it is there for the first moment only.
const SETTLED: Duration = Duration::from_millis(150);

/// Which messages of groups notify.
fn group_choices(_: &Value) -> Choices {
    vec![
        (json!("all"), tr("Every message").to_string()),
        (json!("mentions"), tr("Only mentions and replies").to_string()),
        (json!("none"), tr("No group").to_string()),
    ]
}

/// The cameras a video call can start with. One that was chosen and is not
/// there keeps its place: it may only be unplugged. `there` is nothing until
/// they were looked for.
fn camera_choices(there: Option<&[Camera]>, chosen: &Value) -> Choices {
    let mut choices = vec![(json!("last"), tr("Last used").to_string())];
    choices.extend(there.unwrap_or_default().iter().map(|camera| (json!(camera.id), camera.name.clone())));
    if !choices.iter().any(|(value, _)| value == chosen) {
        let id = chosen.as_str().unwrap_or_default();
        choices.push((chosen.clone(), if there.is_some() { trf("{} (not connected)", id) } else { "…".to_string() }));
    }
    choices
}

/// When Enter sends. By itself that is where there is a keyboard to write with.
fn enter_choices(_: &Value) -> Choices {
    vec![
        (json!("auto"), tr("Automatic").to_string()),
        (json!("on"), tr("Always").to_string()),
        (json!("off"), tr("Never").to_string()),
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
        let calls = self.group(tr("Calls"), &[Row::Camera]);
        let there = self.cameras.clone();
        let cameras = move |chosen: &Value| camera_choices(there.borrow().as_deref(), chosen);
        let camera = self.choice(Row::Camera, tr("Camera for video calls"), cameras);
        // Its name may take a whole line, below: that of one that is gone does
        // not fit beside the title on a phone. Why it is greyed goes first.
        camera.set_use_markup(false);
        camera.set_use_subtitle(true);
        let shown = camera.clone();
        self.bind(move |view| {
            let chosen = shown.selected_item().and_downcast::<gtk::StringObject>();
            let chosen = chosen.map(|chosen| chosen.string()).unwrap_or_default();
            shown.set_subtitle(view.line(&Row::Camera).and_then(|line| line.note).unwrap_or(&chosen));
        });
        calls.add(&camera);
        page.add(&calls);
        let writing = self.group(tr("Writing"), &[Row::EnterSends]);
        writing.add(&self.choice(Row::EnterSends, tr("Enter sends the message"), enter_choices));
        page.add(&writing);
        // Once, when the page is there to be seen.
        let (weak, looked) = (self.me.clone(), Rc::new(Cell::new(false)));
        page.connect_map(move |page| {
            let (weak, page, looked) = (weak.clone(), page.downgrade(), looked.clone());
            glib::timeout_add_local_once(SETTLED, move || {
                if let (Some(this), Some(page)) = (weak.upgrade(), page.upgrade())
                    && page.is_mapped()
                    && !looked.replace(true)
                {
                    this.look_for_cameras();
                }
            });
        });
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
        let links = self.group(tr("Links"), &[Row::LinkPreviews]);
        links.add(&self.switch(Row::LinkPreviews, tr("Preview links"), tr("The site learns that the link was opened")));
        page.add(&links);
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cameras::{Facing, tests::camera};

    #[test]
    fn a_chosen_camera_keeps_its_place_when_it_is_gone() {
        let there = [camera("front", Facing::Front), camera("back", Facing::Back)];
        let last = (json!("last"), tr("Last used").to_string());
        let named = |id: &str| (json!(id), format!("The {id}"));
        let all = vec![last.clone(), named("front"), named("back")];
        assert_eq!(camera_choices(Some(&there), &json!("last")), all);
        assert_eq!(camera_choices(Some(&there), &json!("back")), all);
        let gone = (json!("usb.1"), trf("{} (not connected)", "usb.1"));
        assert_eq!(camera_choices(Some(&there), &json!("usb.1")), [&all[..], std::slice::from_ref(&gone)].concat());
        assert_eq!(camera_choices(Some(&[]), &json!("usb.1")), [last.clone(), gone]);
        assert_eq!(camera_choices(Some(&[]), &json!("last")), std::slice::from_ref(&last));
        // Nothing is said of it before they were looked for.
        assert_eq!(camera_choices(None, &json!("usb.1")), [last.clone(), (json!("usb.1"), "…".to_string())]);
        assert_eq!(camera_choices(None, &json!("last")), [last]);
    }
}
