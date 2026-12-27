//! The accounts: whether each is connected, and a page for each with what can
//! be done about it.

use std::cell::RefCell;

use adw::prelude::*;
use confluence_core::ipc::Request;
use confluence_core::model::{Account, AccountState, BridgeState};
use confluence_core::network::display_name;
use gtk::{glib, pango};

use super::pages::empty;
use super::rows::{Page, Row};
use super::{Dialog, View};
use crate::client::Client;
use crate::explain::explain;
use crate::i18n::{tr, tr_dyn, trn};
use crate::login::At;
use crate::toasts::Toast;
use crate::{motion, network};

/// How an account is doing, as the dot beside it says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Light {
    Well,
    Trying,
    Failed,
    Off,
}

impl Light {
    const ALL: [Light; 4] = [Light::Well, Light::Trying, Light::Failed, Light::Off];

    /// The style class of its colour.
    fn class(self) -> &'static str {
        match self {
            Light::Well => "success",
            Light::Trying => "warning",
            Light::Failed => "error",
            Light::Off => "dim-label",
        }
    }
}

/// The dot and the word for the state of an account. `paused` is what the
/// user chose, whatever its last connection said.
fn state_of(account: &Account, paused: bool) -> (Light, &'static str) {
    if paused {
        return (Light::Off, tr("Paused"));
    }
    match account.state {
        AccountState::Online => (Light::Well, tr("Online")),
        AccountState::Connecting => (Light::Trying, tr("Connecting…")),
        AccountState::Offline => (Light::Off, tr("Offline")),
        AccountState::NeedsLogin => (Light::Failed, tr("Needs to be linked again")),
        // The whole of it is on the account's page.
        AccountState::Error { .. } => (Light::Failed, tr("Error")),
    }
}

/// The same for a network behind it. Through an account that is not connected
/// nothing is, whatever was told last.
fn bridge_state(bridge: &BridgeState, account: &Account, paused: bool) -> (Light, &'static str) {
    if paused || !matches!(account.state, AccountState::Online | AccountState::Connecting) {
        (Light::Off, tr("Offline"))
    } else if bridge.connected {
        (Light::Well, tr("Online"))
    } else {
        (Light::Failed, tr("Offline"))
    }
}

/// Whether the user has to do something about it.
fn needs_attention(account: &Account) -> bool {
    account.needs_verification || matches!(account.state, AccountState::NeedsLogin | AccountState::Error { .. })
}

/// How many there are, and how many need something, for the index.
pub fn summary(accounts: &[Account]) -> String {
    if accounts.is_empty() {
        return tr("No accounts yet").to_string();
    }
    let all = trn("1 account", "{} accounts", accounts.len());
    match accounts.iter().filter(|a| needs_attention(a)).count() {
        0 => all,
        some => format!("{all} · {}", trn("1 needs attention", "{} need attention", some)),
    }
}

/// What an account goes by: the name its owner has there, or its network.
fn name(account: &Account) -> &str {
    account.display_name.as_deref().filter(|name| !name.is_empty()).unwrap_or(network::account_name(account))
}

/// The state of something, as a dot and a word.
struct Lamp {
    root: gtk::Box,
    dot: gtk::Box,
    word: gtk::Label,
}

impl Lamp {
    fn new() -> Lamp {
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("state-dot");
        dot.set_valign(gtk::Align::Center);
        let word = gtk::Label::new(None);
        word.add_css_class("caption");
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.set_valign(gtk::Align::Center);
        root.append(&dot);
        root.append(&word);
        Lamp { root, dot, word }
    }

    /// There is little room beside a name on a phone: long words take two
    /// lines.
    fn beside_a_name(&self) {
        const MOST: i32 = 11;
        self.word.set_max_width_chars(MOST);
        self.word.set_justify(gtk::Justification::Right);
        self.word.set_xalign(1.0);
        self.word.connect_label_notify(|word| word.set_wrap(word.text().chars().count() as i32 > MOST));
    }

    fn show(&self, (light, word): (Light, &str)) {
        for other in Light::ALL {
            self.dot.remove_css_class(other.class());
            self.word.remove_css_class(other.class());
        }
        self.dot.add_css_class(light.class());
        self.word.add_css_class(light.class());
        self.word.set_text(word);
    }
}

/// One account of the list.
struct Listed {
    row: adw::ActionRow,
    lamp: Lamp,
    connected: gtk::Switch,
}

impl Dialog {
    pub(super) fn accounts_page(&self) -> adw::PreferencesPage {
        let page = empty(Page::Accounts);
        let route = adw::ActionRow::new();
        route.set_title(tr("WhatsApp"));
        route.set_subtitle(tr("Choose a WhatsApp connection"));
        route.add_prefix(&network::circle("whatsapp", "small"));
        route.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        route.set_activatable(true);
        let weak = self.me.clone();
        route.connect_activated(move |_| {
            if let Some(this) = weak.upgrade() && let Some(window) = this.window.upgrade() {
                window.link_account(&this.dialog, At::Network("whatsapp"), this.toast.clone());
            }
        });
        let routes = adw::PreferencesGroup::new();
        routes.add(&route);
        page.add(&routes);
        let group = adw::PreferencesGroup::new();
        let add = adw::ActionRow::new();
        add.set_title(tr("Add account"));
        add.set_activatable(true);
        add.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
        let weak = self.me.clone();
        add.connect_activated(move |_| {
            if let Some(this) = weak.upgrade() {
                this.link(None);
            }
        });
        let (shown, weak) = (group.clone(), self.me.clone());
        let rows: RefCell<Vec<(String, Listed)>> = RefCell::default();
        self.bind(move |view| {
            let Some(this) = weak.upgrade() else { return };
            let mut rows = rows.borrow_mut();
            let same = rows.iter().map(|(id, _)| id).eq(view.accounts.iter().map(|a| &a.id));
            if !same || add.parent().is_none() {
                for (_, listed) in rows.drain(..) {
                    shown.remove(&listed.row);
                }
                if add.parent().is_some() {
                    shown.remove(&add);
                }
                *rows = view.accounts.iter().map(|a| (a.id.clone(), this.listed(a))).collect();
                for (_, listed) in rows.iter() {
                    shown.add(&listed.row);
                }
                shown.add(&add);
            }
            for ((id, listed), account) in rows.iter().zip(&view.accounts) {
                listed.row.set_title(name(account));
                listed.row.set_subtitle(&account.label);
                let inactive = account.protocol == confluence_core::model::Protocol::Whatsapp &&
                    view.settings.accounts.whatsapp != confluence_core::model::WhatsappMode::Bridge;
                listed.lamp.show(state_of(account, inactive || !view.settings.connects(id)));
                listed.connected.set_sensitive(!inactive);
                let connected = Row::Connected(id.clone());
                listed.connected.set_visible(view.line(&connected).is_some());
                listed.connected.set_active(view.is_on(&connected));
            }
        });
        page.add(&group);
        page
    }

    fn listed(&self, account: &Account) -> Listed {
        let row = adw::ActionRow::new();
        row.add_css_class("account-row");
        // Names and addresses are the networks': not markup.
        row.set_use_markup(false);
        row.set_title_lines(1);
        row.set_subtitle_lines(1);
        row.set_activatable(true);
        row.add_prefix(&network::circle(network::id_of(account), ""));
        let lamp = Lamp::new();
        lamp.beside_a_name();
        row.add_suffix(&lamp.root);
        let connected = gtk::Switch::new();
        connected.set_valign(gtk::Align::Center);
        connected.set_tooltip_text(Some(tr("Connected")));
        connected.update_property(&[gtk::accessible::Property::Label(tr("Connected"))]);
        row.add_suffix(&connected);
        let (weak, id) = (self.me.clone(), account.id.clone());
        connected.connect_active_notify(move |switch| {
            if let Some(this) = weak.upgrade() {
                this.change(&Row::Connected(id.clone()), switch.is_active().into());
            }
        });
        let (weak, id) = (self.me.clone(), account.id.clone());
        row.connect_activated(move |_| {
            if let Some(this) = weak.upgrade() {
                this.open_account(&id);
            }
        });
        Listed { row, lamp, connected }
    }

    /// Links an account: a new one, or one that was signed out, which goes
    /// straight to the page of its network.
    fn link(&self, again: Option<&Account>) {
        if let Some(window) = self.window.upgrade() {
            window.link_account(&self.dialog, again.map_or(At::Networks, At::Again), self.toast.clone());
        }
    }

    fn open_account(&self, id: &str) {
        let Some(account) = self.accounts.borrow().iter().find(|a| a.id == id).cloned() else { return };
        *self.account.borrow_mut() = Some(account.id.clone());
        self.go_on(network::account_name(&account), |this| this.account_page(&account).upcast());
    }

    /// The page of one account. It leaves with the account.
    fn account_page(&self, account: &Account) -> adw::PreferencesPage {
        let page = empty(Page::Accounts);
        page.add(&self.portrait(account));
        page.add(&self.bridges(account));

        let own = self.group("", &[Row::Reconnect, Row::Unlock, Row::Notifies(account.id.clone())]);
        let reconnect = adw::ActionRow::new();
        reconnect.set_title(tr("Reconnect"));
        reconnect.set_activatable(true);
        reconnect.add_suffix(&gtk::Image::from_icon_name("view-refresh-symbolic"));
        self.follow(&Row::Reconnect, &reconnect, "");
        let (client, toast, id) = (self.client.clone(), self.toast.clone(), account.id.clone());
        reconnect.connect_activated(move |_| {
            // What comes of it is told as a state of the account.
            client.ask(Request::ReconnectAccount { account: id.clone() }, "Could not connect the account", &toast, None);
        });
        own.add(&reconnect);
        let unlock = super::leading(tr("Unlock encrypted history"));
        self.follow(&Row::Unlock, &unlock, "");
        let (weak, id) = (self.me.clone(), account.id.clone());
        unlock.connect_activated(move |_| {
            if let Some(this) = weak.upgrade() {
                ask_recovery_key(&this.dialog, &this.client, &id, this.toast.clone());
            }
        });
        own.add(&unlock);
        own.add(&self.switch(Row::Notifies(account.id.clone()), tr("Notifications"), ""));
        page.add(&own);
        page.add(&self.removal(account));

        let (weak, id) = (self.me.clone(), account.id.clone());
        self.bind(move |view| {
            if view.account(&id).is_some() {
                return;
            }
            // Not in the middle of showing the settings.
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(this) = weak.upgrade().filter(|this| this.account.borrow().is_some()) {
                    this.nav.pop();
                }
            });
        });
        page
    }

    /// Who it is and how it is doing, with the way out when that is badly.
    fn portrait(&self, account: &Account) -> adw::PreferencesGroup {
        let avatar = adw::Avatar::new(96, None, true);
        let centred = |class: &str| {
            let label = gtk::Label::new(None);
            label.set_wrap(true);
            label.set_wrap_mode(pango::WrapMode::WordChar);
            label.set_justify(gtk::Justification::Center);
            label.add_css_class(class);
            label
        };
        let (title, address) = (centred("title-2"), centred("dim-label"));
        let lamp = Lamp::new();
        lamp.root.set_halign(gtk::Align::Center);
        lamp.word.remove_css_class("caption");
        let (failure, again) = (centred("error"), gtk::Button::with_label(tr("Link again")));
        again.add_css_class("pill");
        again.add_css_class("suggested-action");
        again.set_halign(gtk::Align::Center);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.append(&avatar);
        column.append(&title);
        column.append(&address);
        column.append(&lamp.root);
        column.append(&failure);
        column.append(&again);
        title.set_margin_top(6);
        again.set_margin_top(6);
        let (weak, id) = (self.me.clone(), account.id.clone());
        again.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let account = this.accounts.borrow().iter().find(|a| a.id == id).cloned();
            this.link(account.as_ref());
        });
        let id = account.id.clone();
        self.bind(move |view| {
            let Some(account) = view.account(&id) else { return };
            avatar.set_text(Some(name(account)));
            title.set_text(name(account));
            address.set_text(&account.label);
            lamp.show(state_of(account, !view.settings.connects(&id)));
            let why = match &account.state {
                AccountState::Error { message } => tr_dyn(message),
                _ => String::new(),
            };
            failure.set_text(&why);
            failure.set_visible(!why.is_empty());
            again.set_visible(view.line(&Row::LinkAgain).is_some());
        });
        let group = adw::PreferencesGroup::new();
        group.add(&column);
        group
    }

    /// The networks behind an account of Beeper, and whether each is
    /// connected.
    fn bridges(&self, account: &Account) -> adw::PreferencesGroup {
        let group = self.group(tr("Networks"), &[Row::Bridges]);
        let (shown, id) = (group.clone(), account.id.clone());
        let listed = RefCell::new(Vec::new());
        let rows: RefCell<Vec<adw::ActionRow>> = RefCell::default();
        self.bind(move |view: &View| {
            let Some(account) = view.account(&id) else { return };
            let paused = !view.settings.connects(&id);
            let states: Vec<_> = account.bridges.iter().map(|b| (b.clone(), bridge_state(b, account, paused))).collect();
            if *listed.borrow() == states {
                return;
            }
            for row in rows.take() {
                shown.remove(&row);
            }
            for (bridge, state) in &states {
                let row = adw::ActionRow::new();
                row.set_use_markup(false);
                row.set_title(&display_name(&bridge.network));
                // What the bridge says of it is not in any table.
                row.set_subtitle(bridge.detail.as_deref().filter(|_| state.0 == Light::Failed).unwrap_or_default());
                row.add_prefix(&network::circle(&bridge.network, "small"));
                let lamp = Lamp::new();
                lamp.show(*state);
                row.add_suffix(&lamp.root);
                shown.add(&row);
                rows.borrow_mut().push(row);
            }
            *listed.borrow_mut() = states;
        });
        group
    }

    fn removal(&self, account: &Account) -> adw::PreferencesGroup {
        let label = gtk::Label::new(Some(tr("Remove account")));
        let busy = motion::busy(16);
        busy.set_visible(false);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        content.append(&busy);
        content.append(&label);
        let remove = gtk::Button::new();
        remove.set_child(Some(&content));
        remove.add_css_class("pill");
        remove.add_css_class("destructive-action");
        remove.set_halign(gtk::Align::Center);
        let (weak, id) = (self.me.clone(), account.id.clone());
        remove.connect_clicked(move |button| {
            let Some(this) = weak.upgrade() else { return };
            let body = tr("This signs the account out here and deletes its messages from this device.");
            let (client, toast, id) = (this.client.clone(), this.toast.clone(), id.clone());
            let (button, busy) = (button.clone(), busy.clone());
            this.confirm(tr("Remove account?"), body, tr("Remove"), move |sure| {
                if !sure {
                    return;
                }
                // The server may take its time to sign it out.
                button.set_sensitive(false);
                busy.set_visible(true);
                let (client, toast, id) = (client.clone(), toast.clone(), id.clone());
                let (button, busy) = (button.clone(), busy.clone());
                glib::spawn_future_local(async move {
                    if let Err(e) = client.request(Request::RemoveAccount { account: id }).await {
                        toast(explain(&e, "Could not remove the account"));
                        button.set_sensitive(true);
                        busy.set_visible(false);
                    }
                });
            });
        });
        let group = adw::PreferencesGroup::new();
        group.add(&remove);
        group
    }
}

/// Asks for the key that opens the encrypted history of an account.
pub fn ask_recovery_key(parent: &impl IsA<gtk::Widget>, client: &Client, account: &str, toast: Toast) {
    let alert = adw::AlertDialog::new(
        Some(tr("Unlock encrypted history")),
        Some(tr("Enter the account's recovery key to read encrypted messages on this device.")),
    );
    let entry = adw::PasswordEntryRow::new();
    entry.set_title(tr("Recovery key"));
    let group = adw::PreferencesGroup::new();
    group.add(&entry);
    alert.set_extra_child(Some(&group));
    alert.add_responses(&[("cancel", tr("Cancel")), ("unlock", tr("Unlock"))]);
    alert.set_response_appearance("unlock", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("unlock"));
    alert.set_close_response("cancel");
    let (client, account) = (client.clone(), account.to_string());
    alert.connect_response(None, move |_, response| {
        let recovery_key = entry.text().trim().to_string();
        if response == "unlock" && !recovery_key.is_empty() {
            client.ask(Request::Verify { account: account.clone(), recovery_key }, "Could not unlock the messages", &toast, None);
        }
    });
    alert.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use confluence_core::model::Protocol;

    use super::*;
    use crate::network::tests::account;

    #[test]
    fn a_state_has_a_colour_and_few_words() {
        let of = |state| Account { state, ..account("a", Protocol::Matrix) };
        let failed = of(AccountState::Error { message: "no route to host".into() });
        assert_eq!(state_of(&of(AccountState::Online), false), (Light::Well, tr("Online")));
        assert_eq!(state_of(&of(AccountState::Connecting), false).0, Light::Trying);
        assert_eq!(state_of(&of(AccountState::NeedsLogin), false).0, Light::Failed);
        assert_eq!(state_of(&failed, false), (Light::Failed, tr("Error")));
        // It is offline because the user wants it so.
        assert_eq!(state_of(&of(AccountState::Offline), true), (Light::Off, tr("Paused")));
        assert_eq!(state_of(&of(AccountState::Offline), false), (Light::Off, tr("Offline")));
        // What the last connection said is over.
        assert_eq!(state_of(&failed, true).0, Light::Off);
    }

    #[test]
    fn no_network_is_connected_through_an_account_that_is_not() {
        let bridge = |connected| BridgeState { network: "whatsapp".into(), connected, ..Default::default() };
        let online = Account { state: AccountState::Online, ..account("a", Protocol::Matrix) };
        assert_eq!(bridge_state(&bridge(true), &online, false).0, Light::Well);
        assert_eq!(bridge_state(&bridge(false), &online, false).0, Light::Failed);
        assert_eq!(bridge_state(&bridge(true), &online, true), (Light::Off, tr("Offline")));
        let out = Account { state: AccountState::NeedsLogin, ..online };
        assert_eq!(bridge_state(&bridge(true), &out, false).0, Light::Off);
    }

    #[test]
    fn the_index_counts_those_that_need_something() {
        assert_eq!(summary(&[]), tr("No accounts yet"));
        let well = account("a", Protocol::Matrix);
        let locked = Account { needs_verification: true, ..well.clone() };
        let away = Account { state: AccountState::Offline, ..well.clone() };
        let failed = Account { state: AccountState::Error { message: "x".into() }, ..well.clone() };
        assert_eq!(summary(&[well.clone(), away]), trn("1 account", "{} accounts", 2));
        let two = format!("{} · {}", trn("", "{} accounts", 3), trn("", "{} need attention", 2));
        assert_eq!(summary(&[well, locked, failed]), two);
    }

    #[test]
    fn an_account_goes_by_its_name_or_its_network() {
        let nameless = account("a", Protocol::Telegram);
        assert_eq!(name(&nameless), "Telegram");
        assert_eq!(name(&Account { display_name: Some(String::new()), ..nameless.clone() }), "Telegram");
        assert_eq!(name(&Account { display_name: Some("Ana".into()), ..nameless }), "Ana");
    }
}
