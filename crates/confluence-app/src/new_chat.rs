//! Beginning a conversation: a sheet with the contacts of an account, and a
//! second page in it to make a group of some of them.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{glib, pango};
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::*;

use crate::client::Client;
use crate::contacts::People;
use crate::i18n::{tr, tr_dyn};
use crate::toasts::{self, Toast};
use crate::{fit, motion, network};

/// The accounts somebody can be written to from. One that is paused has nobody
/// to ask for its contacts.
pub fn able<'a>(accounts: &'a [Account], settings: Option<&Settings>, has: impl Fn(&str) -> bool) -> Vec<&'a Account> {
    let there = has(feature::CONTACTS);
    let connects = |account: &Account| settings.is_none_or(|settings| settings.connects(&account.id));
    accounts.iter().filter(|account| there && account.features.contacts && connects(account)).collect()
}

/// Whether a group can be made with what is filled in.
fn can_create(name: &str, members: usize) -> bool {
    !name.trim().is_empty() && members > 0
}

/// What an account is called where several can be chosen from.
fn account_text(account: &Account) -> String {
    format!("{} · {}", network::account_name(account), account.label)
}

/// Shows the text of an item, cut where there is no room. In the list, the one
/// that is chosen has a mark.
fn account_factory(choice: &gtk::DropDown, in_list: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_ellipsize(pango::EllipsizeMode::Middle);
        let mark = gtk::Image::from_icon_name("object-select-symbolic");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.append(&label);
        content.append(&mark);
        item.set_child(Some(&content));
    });
    let choice = choice.downgrade();
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let text = item.item().and_downcast::<gtk::StringObject>().map(|text| text.string());
        let content = item.child();
        if let Some(label) = content.as_ref().and_then(|c| c.first_child()).and_downcast::<gtk::Label>() {
            label.set_text(text.as_deref().unwrap_or_default());
        }
        if let Some(mark) = content.and_then(|c| c.last_child()) {
            let on = choice.upgrade().is_some_and(|choice| choice.selected() == item.position());
            mark.set_visible(in_list && on);
        }
    });
    factory
}

/// A field over a list that takes the room there is.
fn over_list(search: &gtk::SearchEntry, content: &impl IsA<gtk::Widget>) -> (gtk::Box, gtk::ScrolledWindow) {
    let above = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    above.add_css_class("toolbar");
    above.append(search);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_vexpand(true);
    scroll.set_child(Some(content));
    (above, scroll)
}

/// The page that makes a group.
struct GroupPage {
    page: adw::NavigationPage,
    account: String,
    people: Rc<People>,
    chips: fit::Wrap,
    chips_scroll: gtk::ScrolledWindow,
    name: gtk::Entry,
    create: gtk::Button,
    /// What is missing, or why it did not work.
    note: gtk::Label,
    busy: Cell<bool>,
}

impl GroupPage {
    /// Shows what is chosen and what can be done with it.
    fn refresh(self: &Rc<Self>) {
        let chosen = self.people.chosen();
        while let Some(chip) = self.chips.first_child() {
            chip.unparent();
        }
        for contact in &chosen {
            let name = gtk::Label::new(Some(&contact.name));
            name.set_ellipsize(pango::EllipsizeMode::End);
            name.set_max_width_chars(18);
            let face = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            face.append(&name);
            face.append(&gtk::Image::from_icon_name("window-close-symbolic"));
            let chip = gtk::Button::new();
            chip.set_child(Some(&face));
            chip.add_css_class("person-chip");
            chip.set_tooltip_text(Some(tr("Remove")));
            let (weak, id) = (Rc::downgrade(self), contact.id.clone());
            chip.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.people.turn(&id);
                }
            });
            self.chips.append(&chip);
        }
        self.chips_scroll.set_visible(!chosen.is_empty());
        self.create.set_sensitive(!self.busy.get() && can_create(&self.name.text(), chosen.len()));
        self.say(if chosen.is_empty() { tr("Add at least one person") } else { "" }, false);
    }

    fn say(&self, text: &str, wrong: bool) {
        self.note.set_text(text);
        self.note.set_visible(!text.is_empty());
        for (class, on) in [("error", wrong), ("dim-label", !wrong)] {
            if on {
                self.note.add_css_class(class);
            } else {
                self.note.remove_css_class(class);
            }
        }
    }

    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.name.set_sensitive(!busy);
        self.create.set_sensitive(!busy && can_create(&self.name.text(), self.people.chosen().len()));
        if busy {
            self.create.set_child(Some(&motion::busy(16)));
        } else {
            self.create.set_label(tr("Create"));
        }
    }
}

/// The sheet, while it is open.
pub struct NewChat {
    dialog: adw::Dialog,
    pages: adw::NavigationView,
    client: Client,
    toast: Toast,
    accounts: Vec<Account>,
    choice: gtk::DropDown,
    people: Rc<People>,
    new_group: gtk::ListBox,
    group: RefCell<Option<Rc<GroupPage>>>,
    /// A conversation is on its way: one at a time.
    busy: Cell<bool>,
    /// Told of the chat that was begun.
    opened: Box<dyn Fn(Chat)>,
    me: Weak<NewChat>,
}

impl NewChat {
    /// Opens the sheet over `parent`, with the first of the `accounts`, or
    /// with the one that has the id `start`. Nothing without any.
    pub fn open(
        parent: &impl IsA<gtk::Widget>,
        client: Client,
        accounts: Vec<Account>,
        start: Option<&str>,
        opened: impl Fn(Chat) + 'static,
    ) -> Option<Rc<NewChat>> {
        if accounts.is_empty() {
            return None;
        }
        let dialog = adw::Dialog::new();
        dialog.set_title(tr("New conversation"));
        dialog.set_content_width(420);
        dialog.set_content_height(600);
        dialog.add_css_class("new-chat");
        let overlay = adw::ToastOverlay::new();
        let toast = toasts::on(&overlay, toasts::USUAL);

        let names: Vec<String> = accounts.iter().map(account_text).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let choice = gtk::DropDown::from_strings(&names);
        choice.set_factory(Some(&account_factory(&choice, false)));
        choice.set_list_factory(Some(&account_factory(&choice, true)));
        choice.set_hexpand(true);
        let at = accounts.iter().position(|account| Some(account.id.as_str()) == start).unwrap_or_default();
        choice.set_selected(at as u32);

        let people = People::new(client.clone(), false);
        let new_group = gtk::ListBox::new();
        new_group.set_selection_mode(gtk::SelectionMode::None);
        new_group.add_css_class("navigation-sidebar");
        new_group.add_css_class("people");
        new_group.append(&Self::group_row());
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&new_group);
        content.append(&people.list);
        let (above, scroll) = over_list(&people.search, &content);
        let which = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        which.add_css_class("toolbar");
        which.append(&choice);
        // With a single one there is nothing to choose.
        which.set_visible(accounts.len() > 1);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.add_top_bar(&which);
        view.add_top_bar(&above);
        view.set_content(Some(&scroll));
        let pages = adw::NavigationView::new();
        pages.add(&adw::NavigationPage::new(&view, tr("New conversation")));
        overlay.set_child(Some(&pages));
        dialog.set_child(Some(&overlay));

        let this = Rc::new_cyclic(|me| NewChat {
            dialog,
            pages,
            client,
            toast,
            accounts,
            choice,
            people,
            new_group,
            group: RefCell::new(None),
            busy: Cell::new(false),
            opened: Box::new(opened),
            me: me.clone(),
        });
        let weak = this.me.clone();
        this.choice.connect_selected_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.show_account();
            }
        });
        let weak = this.me.clone();
        this.people.on_picked(move |contact| {
            if let Some(this) = weak.upgrade() {
                this.begin(contact);
            }
        });
        let weak = this.me.clone();
        this.new_group.connect_row_activated(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.show_group();
            }
        });
        let of = this.dialog.downgrade();
        this.people.search.connect_stop_search(move |_| {
            if let Some(dialog) = of.upgrade() {
                dialog.close();
            }
        });
        this.show_account();
        // On a phone the field would bring up the keyboard, over the list.
        let first: &gtk::Widget = if fit::is_wide() { this.people.search.upcast_ref() } else { this.people.list.upcast_ref() };
        this.dialog.set_focus(Some(first));
        this.dialog.present(Some(parent));
        Some(this)
    }

    pub fn on_closed(&self, closed: impl Fn() + 'static) {
        self.dialog.connect_closed(move |_| closed());
    }

    fn group_row() -> gtk::ListBoxRow {
        let face = gtk::Image::from_icon_name("system-users-symbolic");
        face.add_css_class("archive-face");
        face.set_size_request(40, 40);
        let label = gtk::Label::new(Some(tr("New group")));
        label.set_xalign(0.0);
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.add_css_class("heading");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.append(&face);
        content.append(&label);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&content));
        row
    }

    fn account(&self) -> Option<&Account> {
        self.accounts.get(self.choice.selected() as usize)
    }

    /// Another account has other contacts, and may not have groups.
    fn show_account(&self) {
        let Some(account) = self.account() else { return };
        self.new_group.set_visible(account.features.new_group);
        self.people.show(&account.id);
    }

    /// Opens the conversation with somebody, which the service makes when there
    /// is none.
    fn begin(&self, contact: &Contact) {
        let Some(account) = self.people.account().filter(|_| !self.busy.replace(true)) else { return };
        let (client, weak, contact) = (self.client.clone(), self.me.clone(), contact.id.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(Request::StartChat { account, contact }).await;
            // Closed meanwhile: the user has gone somewhere else.
            let Some(this) = weak.upgrade() else { return };
            this.busy.set(false);
            match reply {
                Ok(Reply::Chat { chat, .. }) => this.go(chat),
                Ok(_) => {}
                Err(e) => (this.toast)(tr_dyn(&format!("{e:#}"))),
            }
        });
    }

    fn go(&self, chat: Chat) {
        (self.opened)(chat);
        self.dialog.close();
    }

    /// Goes to the page for a group. What was filled in there stays for as long
    /// as the account is the same.
    fn show_group(&self) {
        let Some(account) = self.account() else { return };
        let there = self.group.borrow().clone().filter(|group| group.account == account.id);
        let group = there.unwrap_or_else(|| self.group_page(&account.id));
        self.pages.push(&group.page);
        if fit::is_wide() {
            group.people.search.grab_focus();
        }
        *self.group.borrow_mut() = Some(group);
    }

    fn group_page(&self, account: &str) -> Rc<GroupPage> {
        let people = People::new(self.client.clone(), true);
        let chips = fit::Wrap::new(6, fit::Lies::AtStart);
        chips.add_css_class("person-chips");
        let chips_scroll = gtk::ScrolledWindow::new();
        chips_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        chips_scroll.set_propagate_natural_height(true);
        // Two lines and a part of the next, which says that there is more.
        chips_scroll.set_max_content_height(120);
        chips_scroll.set_child(Some(&chips));
        let (above, scroll) = over_list(&people.search, &people.list);
        let name = gtk::Entry::new();
        name.set_placeholder_text(Some(tr("Group name")));
        name.set_hexpand(true);
        let create = gtk::Button::with_label(tr("Create"));
        create.add_css_class("suggested-action");
        let last = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        last.append(&name);
        last.append(&create);
        let note = gtk::Label::new(None);
        note.set_wrap(true);
        note.set_wrap_mode(pango::WrapMode::WordChar);
        note.set_xalign(0.0);
        note.add_css_class("caption");
        let below = gtk::Box::new(gtk::Orientation::Vertical, 6);
        below.add_css_class("group-end");
        below.append(&last);
        below.append(&note);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.add_top_bar(&chips_scroll);
        view.add_top_bar(&above);
        view.set_content(Some(&scroll));
        view.add_bottom_bar(&below);
        view.set_bottom_bar_style(adw::ToolbarStyle::Raised);
        let page = adw::NavigationPage::new(&view, tr("New group"));

        let group = Rc::new(GroupPage {
            page,
            account: account.to_string(),
            people,
            chips,
            chips_scroll,
            name,
            create,
            note,
            busy: Cell::new(false),
        });
        let weak = Rc::downgrade(&group);
        group.people.on_picked(move |_| {
            if let Some(group) = weak.upgrade() {
                group.refresh();
            }
        });
        let weak = Rc::downgrade(&group);
        group.name.connect_changed(move |_| {
            if let Some(group) = weak.upgrade() {
                group.refresh();
            }
        });
        let (weak, of) = (self.me.clone(), Rc::downgrade(&group));
        let create = move || {
            if let (Some(this), Some(group)) = (weak.upgrade(), of.upgrade()) {
                this.create(&group);
            }
        };
        let too = create.clone();
        group.name.connect_activate(move |_| too());
        group.create.connect_clicked(move |_| create());
        let of = self.pages.downgrade();
        group.people.search.connect_stop_search(move |_| {
            if let Some(pages) = of.upgrade() {
                pages.pop();
            }
        });
        group.people.show(account);
        group.refresh();
        group
    }

    fn create(&self, group: &Rc<GroupPage>) {
        let (name, chosen) = (group.name.text().trim().to_string(), group.people.chosen());
        if group.busy.get() || !can_create(&name, chosen.len()) {
            return;
        }
        group.set_busy(true);
        group.say("", false);
        let members = chosen.into_iter().map(|contact| contact.id).collect();
        let request = Request::CreateGroup { account: group.account.clone(), name, members };
        let (client, weak, of) = (self.client.clone(), self.me.clone(), Rc::downgrade(group));
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let (Some(this), Some(group)) = (weak.upgrade(), of.upgrade()) else { return };
            group.set_busy(false);
            match reply {
                Ok(Reply::Chat { chat, .. }) => this.go(chat),
                Ok(_) => {}
                // It stays with what is filled in, to be read and tried again.
                Err(e) => group.say(&tr_dyn(&format!("{e:#}")), true),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::account;

    #[test]
    fn a_group_needs_a_name_and_somebody_in_it() {
        assert!(can_create("Hiking", 1) && can_create("  Hiking ", 3));
        for (name, members) in [("", 0), ("Hiking", 0), ("", 2), ("   ", 2)] {
            assert!(!can_create(name, members), "{name:?} {members}");
        }
    }

    #[test]
    fn only_accounts_with_contacts_begin_a_conversation() {
        let with = |id: &str, contacts| {
            let mut account = account(id, Protocol::Matrix);
            account.features.contacts = contacts;
            account
        };
        let accounts = [with("a", false), with("b", true), with("c", true)];
        let ids = |accounts: Vec<&Account>| accounts.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(able(&accounts, None, |name| name == feature::CONTACTS)), ["b", "c"]);
        // An older service does not know any.
        assert!(able(&accounts, None, |_| false).is_empty());
        assert!(able(&accounts[..1], None, |_| true).is_empty());
        // Nobody can be written to from one that is paused.
        let mut settings = Settings::default();
        assert_eq!(ids(able(&accounts, Some(&settings), |_| true)), ["b", "c"]);
        settings.accounts.connect.insert("b".into(), false);
        assert_eq!(ids(able(&accounts, Some(&settings), |_| true)), ["c"]);
        assert_eq!(account_text(&accounts[1]), "Matrix · b@example");
    }
}
