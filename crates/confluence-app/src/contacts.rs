//! The contacts of an account: a field to look for somebody and the list of
//! who there is, to choose one or, with ticks, several.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use crate::client::Client;
use crate::explain::explain;
use crate::i18n::tr;
use crate::search::{fold, wanted};
use crate::{fit, motion};

/// The digits of a text that is a number, or a part of one, however it is
/// written.
fn digits(text: &str) -> Option<String> {
    let of_number = |c: char| c.is_ascii_digit() || c.is_whitespace() || "+-./()".contains(c);
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    (digits.len() >= 3 && text.chars().all(of_number)).then_some(digits)
}

/// Whether what was written, as `wanted` gives it, is found in a contact.
fn matches(contact: &Contact, wanted: &str) -> bool {
    let number = digits(wanted);
    let has = |text: &str| {
        let in_number = || digits(text).zip(number.as_ref()).is_some_and(|(all, part)| all.contains(part.as_str()));
        fold(text).contains(wanted) || in_number()
    };
    has(&contact.name) || contact.detail.as_deref().is_some_and(has)
}

/// Those the service finds for a query that are not in the list yet: an
/// address that was typed, or somebody whom a long list leaves out.
fn beyond(known: &[Contact], found: Vec<Contact>) -> Vec<Contact> {
    found.into_iter().filter(|contact| !known.iter().any(|k| k.id == contact.id)).collect()
}

/// Whether a contact is one of those that are not to be shown, by the ids or by
/// what else they are known by.
fn is_left_out(contact: &Contact, out: &HashSet<String>) -> bool {
    out.contains(&contact.id) || contact.detail.as_ref().is_some_and(|detail| out.contains(detail))
}

/// A field over a list that takes the room there is.
pub fn over_list(search: &gtk::SearchEntry, content: &impl IsA<gtk::Widget>) -> (gtk::Box, gtk::ScrolledWindow) {
    let above = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    above.add_css_class("toolbar");
    above.append(search);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_vexpand(true);
    scroll.set_child(Some(content));
    (above, scroll)
}

/// Those with a tick, each to be taken off with a tap.
pub struct Chips {
    pub root: gtk::ScrolledWindow,
    chips: fit::Wrap,
}

impl Chips {
    pub fn new() -> Chips {
        let chips = fit::Wrap::new(6, fit::Lies::AtStart);
        chips.add_css_class("person-chips");
        let root = gtk::ScrolledWindow::new();
        root.set_hscrollbar_policy(gtk::PolicyType::Never);
        root.set_propagate_natural_height(true);
        // Two lines and a part of the next, which says that there is more.
        root.set_max_content_height(120);
        root.set_child(Some(&chips));
        Chips { root, chips }
    }

    /// Shows who is chosen by now.
    pub fn show(&self, people: &Rc<People>) {
        while let Some(chip) = self.chips.first_child() {
            chip.unparent();
        }
        let chosen = people.chosen();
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
            let (weak, id) = (Rc::downgrade(people), contact.id.clone());
            chip.connect_clicked(move |_| {
                if let Some(people) = weak.upgrade() {
                    people.turn(&id);
                }
            });
            self.chips.append(&chip);
        }
        self.root.set_visible(!chosen.is_empty());
    }
}

/// What is looked for, and how much of the answer is here.
#[derive(Default)]
struct Look {
    /// As `wanted` gives it.
    wanted: String,
    /// The ids of those the service finds for it. It may know somebody by
    /// another name or number than what the list says.
    found: HashSet<String>,
    /// The whole list is on its way.
    listing: bool,
    /// The whole list did not come.
    unlisted: bool,
    /// What the service finds is on its way.
    asking: bool,
    /// Why the service cannot say who there is.
    trouble: Option<String>,
    /// The first one is to be chosen as soon as there is one.
    entered: bool,
}

impl Look {
    /// Something else is looked for, whatever was found before.
    fn turn_to(&mut self, wanted: String) {
        let (listing, unlisted) = (self.listing, self.unlisted);
        *self = Look { wanted, listing, unlisted, ..Look::default() };
    }

    fn is_busy(&self) -> bool {
        self.listing || self.asking
    }

    /// Whether somebody is shown. `listed` are those of the whole list, the
    /// others are only there for what they were found for.
    fn shows(&self, contact: &Contact, listed: bool) -> bool {
        self.found.contains(&contact.id) || (listed && matches(contact, &self.wanted))
    }

    /// Whether the first one is chosen now. `there` is whether there is one,
    /// and `written` what the field says by now, if it is still on screen.
    /// One that may still come is waited for, but not once something else is
    /// written.
    fn chooses(&mut self, there: bool, written: Option<&str>) -> bool {
        let meant = self.entered && !self.wanted.is_empty() && written == Some(self.wanted.as_str());
        self.entered = meant && !there && self.is_busy();
        meant && there
    }
}

struct Row {
    row: gtk::ListBoxRow,
    contact: Contact,
    tick: Option<gtk::Image>,
    /// It is of the whole list, and not only of what a query found.
    listed: bool,
}

#[derive(Default)]
struct State {
    account: Option<String>,
    rows: Vec<Row>,
    look: Look,
    chosen: Vec<Contact>,
    /// Counts what is looked for: an answer to something earlier is dropped.
    turn: u64,
}

type Told = Box<dyn Fn(&Contact)>;

pub struct People {
    pub search: gtk::SearchEntry,
    pub list: gtk::ListBox,
    /// Under the field while there is nobody to show, and what it says once
    /// nobody is waited for.
    nobody: adw::Bin,
    none: gtk::Label,
    client: Client,
    ticks: bool,
    /// Those who are not to be shown.
    out: RefCell<HashSet<String>>,
    state: RefCell<State>,
    /// Told of the one that was chosen, and with ticks of each change.
    picked: RefCell<Option<Told>>,
    me: Weak<People>,
}

impl People {
    /// With `ticks` several can be chosen.
    pub fn new(client: Client, ticks: bool) -> Rc<People> {
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(tr("Type a name, a number or an address")));
        search.set_hexpand(true);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("navigation-sidebar");
        list.add_css_class("people");
        let none = gtk::Label::new(None);
        none.set_wrap(true);
        none.set_wrap_mode(pango::WrapMode::WordChar);
        none.set_justify(gtk::Justification::Center);
        none.add_css_class("dim-label");
        let nobody = adw::Bin::new();
        nobody.set_margin_top(24);
        nobody.set_margin_start(12);
        nobody.set_margin_end(12);
        list.set_placeholder(Some(&nobody));

        let this = Rc::new_cyclic(|me| People {
            search,
            list,
            nobody,
            none,
            client,
            ticks,
            out: RefCell::default(),
            state: RefCell::default(),
            picked: RefCell::default(),
            me: me.clone(),
        });
        let weak = this.me.clone();
        this.list.set_filter_func(move |row| weak.upgrade().is_some_and(|this| this.is_shown(row)));
        let weak = this.me.clone();
        this.list.connect_row_activated(move |_, row| {
            if let Some(this) = weak.upgrade() {
                this.activated(row);
            }
        });
        let weak = this.me.clone();
        this.search.connect_search_changed(move |search| {
            if let Some(this) = weak.upgrade() {
                this.look_for(&search.text());
            }
        });
        // The first one is what an address that was typed is for.
        let weak = this.me.clone();
        this.search.connect_activate(move |search| {
            let Some(this) = weak.upgrade() else { return };
            // The field tells of what is written a moment later.
            this.look_for(&search.text());
            this.state.borrow_mut().look.entered = true;
            this.choose_first();
        });
        this
    }

    pub fn on_picked(&self, picked: impl Fn(&Contact) + 'static) {
        *self.picked.borrow_mut() = Some(Box::new(picked));
    }

    /// Shows none of these, by their id or by what else they are known by. To
    /// be told before there is anybody.
    pub fn leave_out(&self, out: HashSet<String>) {
        *self.out.borrow_mut() = out;
    }

    /// Those with a tick, in the order they got it.
    pub fn chosen(&self) -> Vec<Contact> {
        self.state.borrow().chosen.clone()
    }

    pub fn account(&self) -> Option<String> {
        self.state.borrow().account.clone()
    }

    /// Shows the contacts of an account. What was looked for stays.
    pub fn show(&self, account: &str) {
        let look = Look { wanted: wanted(&self.search.text()), ..Look::default() };
        let rows = {
            let mut st = self.state.borrow_mut();
            let next = State { account: Some(account.to_string()), look, turn: st.turn + 1, ..State::default() };
            std::mem::replace(&mut *st, next).rows
        };
        // One by one: all at once would take what is shown without any too.
        for row in &rows {
            self.list.remove(&row.row);
        }
        self.ask(None);
        if let Some(query) = self.query() {
            self.ask(Some(query));
        }
    }

    /// What is written in the field.
    fn query(&self) -> Option<String> {
        Some(self.search.text().trim().to_string()).filter(|query| !query.is_empty())
    }

    /// Gives somebody a tick, or takes it off.
    pub fn turn(&self, id: &str) {
        let contact = {
            let mut st = self.state.borrow_mut();
            let State { chosen, rows, .. } = &mut *st;
            let on = !chosen.iter().any(|c| c.id == id);
            let row = rows.iter().find(|row| row.contact.id == id);
            if let Some(tick) = row.and_then(|row| row.tick.as_ref()) {
                show_tick(tick, on);
            }
            match chosen.iter().position(|c| c.id == id) {
                Some(at) => Some(chosen.remove(at)),
                None => row.map(|row| row.contact.clone()).inspect(|contact| chosen.push(contact.clone())),
            }
        };
        if let Some(contact) = contact {
            self.tell(&contact);
        }
    }

    fn tell(&self, contact: &Contact) {
        if let Some(picked) = self.picked.borrow().as_ref() {
            picked(contact);
        }
    }

    /// Chooses the first one that is shown, if that was asked for.
    fn choose_first(&self) {
        if !self.state.borrow().look.entered {
            return;
        }
        let first = (0..).map_while(|at| self.list.row_at_index(at)).find(|row| self.is_shown(row));
        let written = self.search.is_mapped().then(|| wanted(&self.search.text()));
        let chosen = self.state.borrow_mut().look.chooses(first.is_some(), written.as_deref());
        if let Some(row) = first.filter(|_| chosen) {
            self.activated(&row);
            // The next name takes the place of this one.
            self.search.select_region(0, -1);
        }
    }

    fn activated(&self, row: &gtk::ListBoxRow) {
        self.state.borrow_mut().look.entered = false;
        let contact = self.state.borrow().rows.iter().find(|r| r.row == *row).map(|r| r.contact.clone());
        match contact {
            Some(contact) if self.ticks => self.turn(&contact.id),
            Some(contact) => self.tell(&contact),
            None => {}
        }
    }

    fn is_shown(&self, row: &gtk::ListBoxRow) -> bool {
        let st = self.state.borrow();
        st.rows.iter().find(|r| r.row == *row).is_some_and(|row| st.look.shows(&row.contact, row.listed))
    }

    fn look_for(&self, query: &str) {
        let unlisted = {
            let mut st = self.state.borrow_mut();
            let wanted = wanted(query);
            if st.account.is_none() || st.look.wanted == wanted {
                return;
            }
            st.look.turn_to(wanted);
            st.turn += 1;
            st.look.unlisted
        };
        self.list.invalidate_filter();
        match self.query() {
            Some(query) => self.ask(Some(query)),
            None if unlisted => self.ask(None),
            None => self.show_nobody(),
        }
    }

    /// Asks for what is found for a query, or without one for the whole list.
    fn ask(&self, query: Option<String>) {
        let (account, turn) = {
            let mut st = self.state.borrow_mut();
            let Some(account) = st.account.clone() else { return };
            match query {
                Some(_) => st.look.asking = true,
                None => (st.look.listing, st.look.unlisted) = (true, false),
            }
            (account, st.turn)
        };
        self.show_nobody();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(Request::ListContacts { account: account.clone(), query: query.clone() }).await;
            let Some(this) = weak.upgrade() else { return };
            // The whole list counts however late it comes.
            let late = this.state.borrow().turn != turn && query.is_some();
            if late || this.account().as_deref() != Some(account.as_str()) {
                return;
            }
            {
                let look = &mut this.state.borrow_mut().look;
                match query {
                    Some(_) => look.asking = false,
                    None => (look.listing, look.unlisted) = (false, reply.is_err()),
                }
                // Not a toast: each letter would bring one more.
                look.trouble = reply.as_ref().err().map(|e| explain(e, "Could not load the list"));
            }
            if let Ok(Reply::Contacts { contacts }) = reply {
                this.add(contacts, query.is_none());
            }
            this.show_nobody();
            this.choose_first();
        });
    }

    /// Says why there is nobody, for when that is so.
    fn show_nobody(&self) {
        let st = self.state.borrow();
        self.none.set_text(st.look.trouble.as_deref().unwrap_or(tr("No results")));
        let waiting = self.nobody.child().is_some_and(|child| child != self.none);
        if !st.look.is_busy() {
            self.nobody.set_child(Some(&self.none));
        } else if !waiting {
            // A new one each time: a spinner that was hidden for a while does
            // not draw anything any more.
            let busy = motion::busy_with(24, tr("Loading…"), gtk::Orientation::Vertical);
            busy.add_css_class("dim-label");
            self.nobody.set_child(Some(&busy));
        }
    }

    /// `listed` is whether these are the whole list, and not what was found.
    fn add(&self, mut contacts: Vec<Contact>, listed: bool) {
        contacts.retain(|contact| !is_left_out(contact, &self.out.borrow()));
        let rows = {
            let mut st = self.state.borrow_mut();
            if !listed {
                st.look.found = contacts.iter().map(|contact| contact.id.clone()).collect();
            }
            std::mem::take(&mut st.rows)
        };
        // What was found for an earlier query has had its time, and so has what
        // the whole list brings again.
        let again = |row: &Row| !listed || contacts.iter().any(|c| c.id == row.contact.id);
        let (gone, mut rows): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|row| !row.listed && again(row));
        for row in &gone {
            self.list.remove(&row.row);
        }
        let known: Vec<Contact> = rows.iter().map(|row| row.contact.clone()).collect();
        let mut contacts = beyond(&known, contacts);
        contacts.sort_by_cached_key(|contact| fold(&contact.name));
        let chosen = self.chosen();
        for contact in contacts {
            let on = chosen.iter().any(|c| c.id == contact.id);
            let (row, tick) = row(&contact, self.ticks.then_some(on));
            self.list.append(&row);
            rows.push(Row { row, contact, tick, listed });
        }
        self.state.borrow_mut().rows = rows;
        self.list.invalidate_filter();
    }
}

fn show_tick(tick: &gtk::Image, on: bool) {
    tick.set_icon_name(Some("object-select-symbolic"));
    if on {
        tick.add_css_class("on");
    } else {
        tick.remove_css_class("on");
    }
}

/// `tick` is whether it has one, where there are any.
fn row(contact: &Contact, tick: Option<bool>) -> (gtk::ListBoxRow, Option<gtk::Image>) {
    let avatar = adw::Avatar::new(40, Some(&contact.name), true);
    if let Some(face) = contact.avatar.as_deref().and_then(|path| gdk::Texture::from_filename(path).ok()) {
        avatar.set_custom_image(Some(&face));
    }
    let line = |text: &str, classes: &[&str]| {
        let label = gtk::Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_ellipsize(pango::EllipsizeMode::End);
        for class in classes {
            label.add_css_class(class);
        }
        label
    };
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    text.append(&line(&contact.name, &["heading"]));
    if let Some(detail) = contact.detail.as_deref().filter(|detail| !detail.is_empty() && *detail != contact.name) {
        text.append(&line(detail, &["caption", "dim-label"]));
    }
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.append(&avatar);
    content.append(&text);
    let tick = tick.map(|on| {
        let tick = gtk::Image::new();
        tick.add_css_class("person-tick");
        tick.set_valign(gtk::Align::Center);
        show_tick(&tick, on);
        content.append(&tick);
        tick
    });
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    (row, tick)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(id: &str, name: &str, detail: Option<&str>) -> Contact {
        Contact { id: id.into(), name: name.into(), detail: detail.map(Into::into), ..Contact::default() }
    }

    #[test]
    fn somebody_is_found_by_name_number_or_address() {
        let elena = contact("e", "Élena Brandt", Some("+49 30 0113"));
        for query in ["", "elena", "BRANDT", "0113", "+49 30"] {
            assert!(matches(&elena, &wanted(query)), "{query}");
        }
        assert!(!matches(&elena, &wanted("bruno")));
        assert!(!matches(&contact("x", "Bruno", None), &wanted("0113")));
    }

    #[test]
    fn a_number_is_the_same_however_it_is_written() {
        let elena = contact("e", "Élena Brandt", Some("+1 555 0113"));
        for query in ["+15550113", "555-0113", "(555) 01.13", "15550", "1 555 01"] {
            assert!(matches(&elena, &wanted(query)), "{query}");
        }
        for query in ["+15550114", "1 3", "+1 555 0113 x"] {
            assert!(!matches(&elena, &wanted(query)), "{query}");
        }
        // The digits of an address are no number.
        assert!(!matches(&contact("m", "Marta", Some("@marta1:s2.org")), &wanted("1-2")));
        assert!(!matches(&contact("m", "Marta", Some("@m123:s45.org")), &wanted("234")));
    }

    #[test]
    fn whom_the_service_finds_is_shown_whatever_the_list_says() {
        let vera = contact("v", "Vera", Some("+1 555 0120"));
        let mut look = Look::default();
        look.turn_to(wanted("@verita"));
        assert!(!look.shows(&vera, true));
        look.found = HashSet::from(["v".to_string()]);
        assert!(look.shows(&vera, true) && look.shows(&vera, false));
        // For what was looked for then, and nothing else.
        look.turn_to(wanted("+1 555"));
        assert!(look.shows(&vera, true) && !look.shows(&vera, false));
        look.turn_to(wanted("bruno"));
        assert!(!look.shows(&vera, true));
    }

    #[test]
    fn enter_chooses_only_whom_it_was_meant_for() {
        let look = |wanted: &str, asking| Look { wanted: wanted.into(), asking, entered: true, ..Look::default() };
        // Somebody is there already.
        let mut now = look("noor", true);
        assert!(now.chooses(true, Some("noor")) && !now.entered);
        // Once.
        assert!(!now.chooses(true, Some("noor")));

        // That one is still to come.
        let mut later = look("+1 555 0199", true);
        assert!(!later.chooses(false, Some("+1 555 0199")) && later.entered);
        later.asking = false;
        assert!(later.chooses(true, Some("+1 555 0199")));
        // The whole list may have somebody when the query found nobody.
        let mut listing = Look { listing: true, ..look("noor", false) };
        assert!(!listing.chooses(false, Some("noor")) && listing.entered);
        // Nobody comes: whoever is shown afterwards was not meant.
        let mut nobody = look("zzz", false);
        assert!(!nobody.chooses(false, Some("zzz")) && !nobody.entered);

        // Something else is written by now, or the page is not there any more.
        for written in [Some("noo"), None] {
            let mut other = look("noor", true);
            assert!(!other.chooses(true, written) && !other.entered, "{written:?}");
        }
        let mut turned = look("noor", true);
        turned.turn_to("ana".into());
        assert!(!turned.chooses(true, Some("ana")));
        // With an empty field the first one is nobody in particular.
        assert!(!look("", false).chooses(true, Some("")));
    }

    #[test]
    fn what_is_typed_adds_only_who_is_not_there() {
        let known = [contact("a", "Ana", None), contact("b", "Bruno", None)];
        let found = vec![contact("b", "Bruno", None), contact("+1 555", "+1 555", None)];
        assert_eq!(beyond(&known, found), [contact("+1 555", "+1 555", None)]);
        assert_eq!(beyond(&[], Vec::new()), []);
    }
}
