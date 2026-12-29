//! Search over the chat list: which chats it finds, and under them the
//! messages it finds in every account.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use crate::bubbles::one_line;
use crate::chat_row::{self, Mark, Measure, Preview, list_time};
use crate::chat_search::{excerpt, marked};
use crate::client::Client;
use crate::explain::explain;
use crate::i18n::tr;
use crate::message_menu::text_of;
use crate::paging::{self, Back};
use crate::toasts::Toast;
use crate::transfers::{Key, key_of};

/// An offline account still has searchable history. A different WhatsApp
/// connection is outside the route selected in Settings.
pub fn includes(id: &str, protocol: Protocol, routes: bool, settings: Option<&Settings>) -> bool {
    !routes || protocol != Protocol::Whatsapp || settings.is_some_and(|s| s.uses(id, protocol))
}

/// The next page is asked for this many pixels before the end of the list.
const NEAR_END: f64 = 300.0;
/// Letters before what was found in a message: the list is narrow.
const BEFORE: usize = 10;

/// Whether a character is only the accent of the one before it.
fn is_accent(c: char) -> bool {
    matches!(
        c,
        '\u{300}'..='\u{36f}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{fe20}'..='\u{fe2f}'
    )
}

/// A text as it is compared: in lower case and without accents.
pub fn fold(text: &str) -> String {
    glib::normalize(text, glib::NormalizeMode::All).to_lowercase().chars().filter(|c| !is_accent(*c)).collect()
}

/// What a search is about, once it is written as `fold` does.
pub fn wanted(query: &str) -> String {
    fold(&one_line(query))
}

/// Where a chat was found. The better one is greater.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Hit {
    /// In what was said last.
    Said,
    Named,
}

/// Whether a search for `wanted` finds a chat, by its name or by the line
/// that is under it.
pub fn hit(chat: &Chat, wanted: &str) -> Option<Hit> {
    if wanted.is_empty() {
        None
    } else if fold(&chat.name).contains(wanted) {
        Some(Hit::Named)
    } else {
        fold(&Preview::of(chat).line()).contains(wanted).then_some(Hit::Said)
    }
}

/// Whether the service finds a message for `query`: it looks for just that in
/// the text, in upper or in lower case.
fn says(m: &Message, query: &str) -> bool {
    text_of(m).is_some_and(|text| text.to_lowercase().contains(&query.to_lowercase()))
}

/// What became of a message that was found.
#[derive(PartialEq, Debug)]
pub enum Fate<'a> {
    Same,
    /// It says something else, with what was looked for still in it.
    Told(&'a Message),
    /// It was deleted, or does not say that any more.
    Gone,
}

/// `now` is what the service tells of messages of that chat.
pub fn fate<'a>(id: &str, now: &'a [Message], query: &str) -> Fate<'a> {
    match now.iter().rfind(|m| m.id == id) {
        None => Fate::Same,
        Some(m) if says(m, query) => Fate::Told(m),
        Some(_) => Fate::Gone,
    }
}

/// What one account has found so far.
struct Source {
    account: String,
    back: Back,
    /// Not shown yet, the newest first.
    waiting: VecDeque<Message>,
}

/// The messages of all of them in one order, the newest first.
#[derive(Default)]
struct Merge(Vec<Source>);

/// Where a page starts, and in which account.
type Page = (String, Option<Timestamp>, Option<String>);

impl Merge {
    fn over(accounts: impl IntoIterator<Item = String>) -> Merge {
        Merge(accounts.into_iter().map(|account| Source { account, back: Back::default(), waiting: VecDeque::new() }).collect())
    }

    /// The pages without which it is not known what comes next.
    fn needed(&mut self) -> Vec<Page> {
        let short = self.0.iter_mut().filter(|source| source.waiting.is_empty());
        short.filter_map(|source| source.back.ask().map(|(before, id)| (source.account.clone(), before, id))).collect()
    }

    fn of(&mut self, account: &str) -> Option<&mut Source> {
        self.0.iter_mut().find(|source| source.account == account)
    }

    fn took(&mut self, account: &str, page: Vec<Message>, more: bool) {
        if let Some(source) = self.of(account) {
            source.back.took(&page, more);
            source.waiting.extend(page);
        }
    }

    /// An account that cannot answer does not hold up the others.
    fn gave_up(&mut self, account: &str) {
        if let Some(source) = self.of(account) {
            source.back.end();
        }
    }

    /// Changes what is not shown yet. One goes where `keep` says no.
    fn retain(&mut self, mut keep: impl FnMut(&mut Message) -> bool) {
        for source in &mut self.0 {
            source.waiting.retain_mut(&mut keep);
        }
    }

    /// The next message, unless one that is still to come may be newer.
    fn next(&mut self) -> Option<Message> {
        if self.0.iter().any(|source| source.waiting.is_empty() && !source.back.is_ended()) {
            return None;
        }
        let ts = |source: &Source| source.waiting.front().map(|m| m.ts);
        // Of two with one time, the one of the account linked first.
        let newest = self.0.iter().map(ts).max().flatten()?;
        self.0.iter_mut().find(|source| ts(source) == Some(newest))?.waiting.pop_front()
    }

    fn is_over(&self) -> bool {
        self.0.iter().all(|source| source.waiting.is_empty() && source.back.is_ended())
    }
}

/// The chat a message was found in.
pub struct Place {
    pub chat: Chat,
    /// Its network, where that is to be told.
    pub network: Option<String>,
}

/// Finds a chat by its account and its id.
type Whose = Box<dyn Fn(&str, &str) -> Option<Place>>;

/// What the search needs from the window.
pub struct Links {
    pub place: Whose,
    pub measure: Box<dyn Fn() -> Measure>,
    /// A message was chosen.
    pub open: Box<dyn Fn(Key)>,
    /// There is more, or it is known now that there is nothing.
    pub changed: Box<dyn Fn()>,
}

struct Row {
    row: gtk::ListBoxRow,
    content: gtk::Box,
    avatar: adw::Avatar,
    text: gtk::Label,
    key: Key,
}

impl Row {
    fn new(m: &Message, place: &Place, query: &str, measure: Measure) -> Row {
        let chat = &place.chat;
        let avatar = adw::Avatar::new(measure.avatar, Some(&chat.name), true);
        if let Some(face) = chat.avatar.as_deref().and_then(|path| gdk::Texture::from_filename(path).ok()) {
            avatar.set_custom_image(Some(&face));
        }
        let line = |text: &str, class: &str| {
            let label = gtk::Label::new(Some(text));
            label.set_xalign(0.0);
            label.set_single_line_mode(true);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.add_css_class(class);
            label
        };
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        title.set_hexpand(true);
        title.append(&line(&chat.name, "heading"));
        if chat.archived {
            title.append(&chat_row::archived_tag());
        }
        let time = gtk::Label::new(Some(&list_time(m.ts)));
        time.add_css_class("caption");
        time.add_css_class("dim-label");
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        top.append(&title);
        top.append(&time);

        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        bottom.set_height_request(20);
        let who = match chat.kind {
            _ if m.outgoing => tr("You"),
            ChatKind::Direct => "",
            _ => m.sender_name.as_str(),
        };
        if !who.is_empty() {
            let who = gtk::Label::new(Some(&format!("{who}:")));
            who.set_ellipsize(pango::EllipsizeMode::End);
            who.set_max_width_chars(16);
            bottom.append(&who);
        }
        let text = line("", "dim-label");
        text.set_hexpand(true);
        bottom.append(&text);

        let lines = gtk::Box::new(gtk::Orientation::Vertical, 1);
        lines.set_valign(gtk::Align::Center);
        lines.append(&top);
        lines.append(&bottom);
        let content = chat_row::content(measure);
        content.append(&lines);
        let mark = Mark::new();
        mark.show(place.network.as_deref());
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&mark.around(&avatar, &content)));
        let this = Row { row, content, avatar, text, key: key_of(m) };
        this.say(m, query);
        this
    }

    /// Shows what the message says, around what was looked for.
    fn say(&self, m: &Message, query: &str) {
        let (said, found) = excerpt(text_of(m).unwrap_or_default(), query, BEFORE);
        self.text.set_markup(&marked(&said, found));
    }
}

#[derive(Default)]
struct State {
    query: String,
    merge: Merge,
    rows: Vec<Row>,
    /// How many of them there are to be.
    wanted: usize,
    /// The rows are still those of the search before.
    old: bool,
    /// Counts the searches: an answer to an earlier one is dropped.
    turn: u64,
}

/// The messages that were found, with their heading.
pub struct Found {
    pub root: gtk::Box,
    list: gtk::ListBox,
    client: Client,
    toast: Toast,
    links: Links,
    state: RefCell<State>,
    me: Weak<Found>,
}

/// What stands over a part of the results.
pub fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("heading");
    label.add_css_class("list-heading");
    label.set_visible(false);
    label
}

impl Found {
    pub fn new(client: Client, toast: Toast, scroll: &gtk::ScrolledWindow, links: Links) -> Rc<Found> {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("navigation-sidebar");
        list.set_adjustment(Some(&scroll.vadjustment()));
        let heading = heading(tr("Messages"));
        heading.set_visible(true);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&heading);
        root.append(&list);
        root.set_visible(false);

        let this = Rc::new_cyclic(|me| Found { root, list, client, toast, links, state: RefCell::default(), me: me.clone() });
        let weak = this.me.clone();
        this.list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let key = this.state.borrow().rows.get(row.index() as usize).map(|row| row.key.clone());
            if let Some(key) = key {
                (this.links.open)(key);
            }
        });
        let weak = this.me.clone();
        let look = move |adjustment: &gtk::Adjustment| {
            if adjustment.value() + adjustment.page_size() >= adjustment.upper() - NEAR_END
                && let Some(this) = weak.upgrade()
            {
                this.go_on();
            }
        };
        scroll.vadjustment().connect_value_changed(look.clone());
        // A window higher than a page has nothing to scroll.
        scroll.vadjustment().connect_changed(look);
        this
    }

    /// Looks for messages in these accounts, or for none without a query.
    pub fn look_for(&self, query: &str, accounts: impl IntoIterator<Item = String>) {
        let query = query.trim();
        let same_sources;
        {
            let mut st = self.state.borrow_mut();
            let accounts: Vec<_> = accounts.into_iter().collect();
            same_sources = st.merge.0.iter().map(|s| &s.account).eq(accounts.iter());
            if st.query == query && (query.is_empty() || same_sources) {
                return;
            }
            let rows = std::mem::take(&mut st.rows);
            let merge = if query.is_empty() { Merge::default() } else { Merge::over(accounts) };
            *st = State { query: query.to_string(), merge, old: !rows.is_empty(), rows, wanted: paging::FOUND as usize, turn: st.turn + 1 };
        }
        // Discard results from a deselected route, including late replies.
        let clear = query.is_empty() || !same_sources;
        if clear {
            self.clear();
        }
        self.fill();
    }

    /// Looks for the same once more: a chat goes by another name now, and so
    /// may what was found in it.
    pub fn look_again(&self) {
        let (query, accounts) = {
            let mut st = self.state.borrow_mut();
            let accounts: Vec<String> = st.merge.0.iter().map(|source| source.account.clone()).collect();
            (std::mem::take(&mut st.query), accounts)
        };
        if !query.is_empty() {
            self.look_for(&query, accounts);
        }
    }

    /// Whether nothing was found, as far as is known.
    pub fn is_empty(&self) -> bool {
        self.state.borrow().rows.is_empty()
    }

    /// Whether some account has not said yet what it finds.
    pub fn is_looking(&self) -> bool {
        !self.state.borrow().merge.is_over()
    }

    pub fn fit(&self, measure: Measure) {
        for row in &self.state.borrow().rows {
            row.avatar.set_size(measure.avatar);
            chat_row::fit(&row.content, measure);
        }
    }

    fn clear(&self) {
        // Not while the state is taken: the list tells of what it loses.
        let rows = std::mem::take(&mut self.state.borrow_mut().rows);
        for row in rows {
            self.list.remove(&row.row);
        }
        self.state.borrow_mut().old = false;
    }

    /// The end of the rows is near.
    fn go_on(&self) {
        {
            let mut st = self.state.borrow_mut();
            if st.old || st.rows.len() < st.wanted || st.merge.is_over() {
                return;
            }
            st.wanted += paging::FOUND as usize;
        }
        // Not from in here: the list is about to be laid out.
        let weak = self.me.clone();
        glib::idle_add_local_once(move || {
            if let Some(this) = weak.upgrade() {
                this.fill();
            }
        });
    }

    /// Shows what there is up to the number wanted, and asks for what is
    /// missing.
    fn fill(&self) {
        let (found, over) = {
            let mut st = self.state.borrow_mut();
            let mut found = Vec::new();
            let have = if st.old { 0 } else { st.rows.len() };
            while have + found.len() < st.wanted {
                let Some(m) = st.merge.next() else { break };
                found.extend((self.links.place)(&m.account, &m.chat).map(|place| (m, place)));
            }
            (found, st.merge.is_over())
        };
        if self.state.borrow().old && (over || !found.is_empty()) {
            self.clear();
        }
        let (query, measure) = (self.state.borrow().query.clone(), (self.links.measure)());
        for (m, place) in &found {
            let row = Row::new(m, place, &query, measure);
            self.list.append(&row.row);
            self.state.borrow_mut().rows.push(row);
        }
        self.root.set_visible(!self.is_empty());
        self.ask();
        (self.links.changed)();
    }

    fn ask(&self) {
        let (pages, query, turn) = {
            let mut st = self.state.borrow_mut();
            let short = st.old || st.rows.len() < st.wanted;
            (if short { st.merge.needed() } else { Vec::new() }, st.query.clone(), st.turn)
        };
        for (account, before, before_id) in pages {
            let (client, weak, query) = (self.client.clone(), self.me.clone(), query.clone());
            glib::spawn_future_local(async move {
                let request =
                    Request::SearchMessages { account: account.clone(), chat: None, query, before, before_id, limit: paging::FOUND };
                let reply = client.request(request).await;
                let Some(this) = weak.upgrade().filter(|this| this.state.borrow().turn == turn) else { return };
                match reply {
                    Ok(Reply::Messages { messages, more }) => this.state.borrow_mut().merge.took(&account, messages, more),
                    Ok(_) => this.state.borrow_mut().merge.gave_up(&account),
                    Err(e) => {
                        this.state.borrow_mut().merge.gave_up(&account);
                        (this.toast)(explain(&e, "Could not search"));
                    }
                }
                this.fill();
            });
        }
    }

    /// Messages of a chat are there or have changed: a deletion for everyone
    /// and an edit are told like this.
    pub fn messages(&self, account: &str, chat: &str, messages: &[Message]) {
        let query = self.state.borrow().query.clone();
        if query.is_empty() {
            return;
        }
        let of_chat = |key: &Key| key.0 == account && key.1 == chat;
        self.drop_rows(|key| of_chat(key) && fate(&key.2, messages, &query) == Fate::Gone);
        let mut st = self.state.borrow_mut();
        for row in st.rows.iter().filter(|row| of_chat(&row.key)) {
            if let Fate::Told(m) = fate(&row.key.2, messages, &query) {
                row.say(m, &query);
            }
        }
        st.merge.retain(|m| {
            if m.account == account
                && m.chat == chat
                && let Fate::Told(now) = fate(&m.id, messages, &query)
            {
                *m = now.clone();
            }
            true
        });
    }

    /// A message was deleted.
    pub fn forget(&self, account: &str, chat: &str, id: &str) {
        self.drop_rows(|key| key.0 == account && key.1 == chat && key.2 == id);
    }

    /// A chat is gone, with everything that was said there.
    pub fn forget_chat(&self, account: &str, chat: &str) {
        self.drop_rows(|key| key.0 == account && key.1 == chat);
    }

    /// Takes off what is gone, also from what waits to be shown.
    fn drop_rows(&self, gone: impl Fn(&Key) -> bool) {
        let rows = {
            let mut st = self.state.borrow_mut();
            st.merge.retain(|m| !gone(&key_of(m)));
            let (rows, kept): (Vec<Row>, Vec<Row>) = std::mem::take(&mut st.rows).into_iter().partition(|row| gone(&row.key));
            st.rows = kept;
            rows
        };
        for row in &rows {
            self.list.remove(&row.row);
        }
        if !rows.is_empty() {
            // Others take their places: scrolling goes on only from a whole
            // page.
            self.fill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(name: &str, preview: &str) -> Chat {
        Chat { name: name.into(), preview: preview.into(), ..Chat::default() }
    }

    fn message(account: &str, id: &str, ts: Timestamp) -> Message {
        Message { account: account.into(), id: id.into(), ts, ..Message::default() }
    }

    #[test]
    fn search_uses_only_the_selected_whatsapp_route() {
        let wa = Protocol::Whatsapp;
        let mut s = Settings::default();
        for (mode, chats, native, web) in [
            (WhatsappMode::Arton, true, true, false),
            (WhatsappMode::Arton, false, false, false),
            (WhatsappMode::Bridge, false, false, true),
            (WhatsappMode::Matrix, true, false, false),
            (WhatsappMode::None, false, false, false),
        ] {
            s.accounts.whatsapp = mode;
            s.accounts.whatsapp_chats = chats;
            assert_eq!(includes(NATIVE_WHATSAPP, wa, true, Some(&s)), native);
            assert_eq!(includes("web", wa, true, Some(&s)), web);
            assert!(includes("matrix", Protocol::Matrix, true, Some(&s)));
            assert!(includes("telegram", Protocol::Telegram, true, Some(&s)));
        }
        assert!(!includes("web", wa, true, None));
        assert!(includes("web", wa, false, None));
    }

    #[test]
    fn accents_and_capitals_do_not_count() {
        for (text, folded) in [("Niño", "nino"), ("ÉLENA Íñigo", "elena inigo"), ("e\u{301}", "e"), ("İstanbul", "istanbul"), ("ÅSE", "ase"), ("Привет", "привет"), ("😀", "😀")] {
            assert_eq!(fold(text), folded);
        }
        assert_eq!(wanted("  Dos  Palabras \n"), "dos palabras");
        let place = chat("Familia Núñez", "");
        for query in ["nunez", "NÚÑ", " fam", "familia nu"] {
            assert_eq!(hit(&place, &wanted(query)), Some(Hit::Named), "{query}");
        }
        assert_eq!(hit(&chat("nino", ""), &wanted("niño")), Some(Hit::Named));
        assert_eq!(hit(&place, &wanted("ana")), None);
    }

    #[test]
    fn what_was_said_last_is_found_too_and_comes_after_the_names() {
        let said = chat("Family", "Mañana a las ocho");
        assert_eq!(hit(&said, &wanted("manana")), Some(Hit::Said));
        assert!(Hit::Named > Hit::Said);
        // As it is shown: with the word for a sticker, and who sent it.
        let group = Chat { kind: ChatKind::Group, ..chat("Family", "Íñigo: 🏷") };
        assert_eq!(hit(&group, &wanted("inigo")), Some(Hit::Said));
        assert_eq!(hit(&group, &wanted(tr("Sticker"))), Some(Hit::Said));
        // An archived one is looked at like any other.
        assert_eq!(hit(&Chat { archived: true, ..said.clone() }, &wanted("family")), Some(Hit::Named));
        // Nothing asked for finds nothing.
        assert_eq!(hit(&said, &wanted("  ")), None);
    }

    fn shown(merge: &mut Merge) -> Vec<String> {
        std::iter::from_fn(|| merge.next()).map(|m| m.id).collect()
    }

    #[test]
    fn what_the_accounts_found_is_one_list() {
        let mut merge = Merge::over(["a".to_string(), "b".to_string()]);
        assert_eq!(merge.needed(), [("a".into(), None, None), ("b".into(), None, None)]);
        // Each is asked once.
        assert!(merge.needed().is_empty() && !merge.is_over());
        merge.took("a", vec![message("a", "a9", 90), message("a", "a3", 30)], true);
        // The other one may have a newer message still.
        assert_eq!(shown(&mut merge), [""; 0]);
        merge.took("b", vec![message("b", "b7", 70), message("b", "b3", 30), message("b", "b1", 10)], false);
        // After the last one known of an account, another may come between.
        assert_eq!(shown(&mut merge), ["a9", "b7", "a3"]);
        assert_eq!(merge.needed(), [("a".into(), Some(30), Some("a3".into()))]);
        merge.took("a", vec![message("a", "a2", 20)], false);
        assert_eq!(shown(&mut merge), ["b3", "a2", "b1"]);
        assert!(merge.is_over() && merge.needed().is_empty());
    }

    #[test]
    fn what_was_found_follows_an_edit_and_a_deletion() {
        let said = |id: &str, content| Message { content, ..message("a", id, 10) };
        let text = |id: &str, body: &str| said(id, Content::Text { body: body.into() });
        let edited = text("m1", "GO\u{a0}back");
        let photo = said("m4", Content::Media(Media { caption: Some("Go back there".into()), ..Media::default() }));
        let now = [text("m1", "Nothing"), edited.clone(), text("m2", "Something else"), said("m3", Content::Deleted), photo.clone()];
        // The last word counts.
        assert_eq!(fate("m1", &now, "go"), Fate::Told(&edited));
        assert_eq!(fate("m2", &now, "go"), Fate::Gone);
        assert_eq!(fate("m3", &now, "go"), Fate::Gone);
        assert_eq!(fate("m4", &now, "BACK there"), Fate::Told(&photo));
        // Nothing was said of this one.
        assert_eq!(fate("m9", &now, "go"), Fate::Same);

        // The same for those that wait to be shown.
        let mut merge = Merge::over(["a".to_string()]);
        merge.needed();
        merge.took("a", vec![message("a", "a3", 30), message("a", "a2", 20), message("a", "a1", 10)], false);
        merge.retain(|m| {
            m.id.push('!');
            m.id != "a2!"
        });
        assert_eq!(shown(&mut merge), ["a3!", "a1!"]);
    }

    #[test]
    fn an_account_that_cannot_answer_holds_up_nothing() {
        let mut merge = Merge::over(["a".to_string(), "b".to_string()]);
        merge.needed();
        merge.took("a", vec![message("a", "a1", 10)], false);
        merge.gave_up("b");
        assert_eq!(shown(&mut merge), ["a1"]);
        assert!(merge.is_over());
        // Without accounts there is nothing to wait for.
        assert!(Merge::default().is_over());
    }
}
