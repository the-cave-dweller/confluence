//! Search in one conversation: a field in the place of its title, and what
//! was found in the place of its messages.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use crate::bubbles::{clock, day_label, one_line};
use crate::client::Client;
use crate::empty_state::Empty;
use crate::explain::explain;
use crate::i18n::{tr, trf};
use crate::message_menu::text_of;
use crate::paging::{self, Back};
use crate::search::{Fate, fate};
use crate::toasts::Toast;

/// Characters shown before the first match in a line.
const BEFORE: usize = 24;
/// The next page is asked for this many pixels before the end of the list.
const NEAR_END: f64 = 300.0;

/// The part of a text around the first place where `query` is in it, in one
/// line, and where the match is in that. Letters count the same in upper and
/// in lower case. No more than `before` letters go before the match.
pub fn excerpt(text: &str, query: &str, before: usize) -> (String, Option<Range<usize>>) {
    let line: Vec<char> = one_line(text).chars().collect();
    let lower = |c: char| c.to_lowercase().collect::<String>();
    let wanted: Vec<String> = one_line(query).chars().map(lower).collect();
    let folded: Vec<String> = line.iter().map(|c| lower(*c)).collect();
    let found = folded.windows(wanted.len().max(1)).position(|part| !wanted.is_empty() && part == wanted);
    let Some(at) = found else { return (line.into_iter().collect(), None) };
    // From the start of a word where one is near.
    let mut from = at.saturating_sub(before);
    if from > 0
        && let Some(space) = line[from..at].iter().position(|c| *c == ' ')
    {
        from += space + 1;
    }
    let mut out = if from > 0 { "…".to_string() } else { String::new() };
    out.extend(&line[from..at]);
    let start = out.len();
    out.extend(&line[at..at + wanted.len()]);
    let end = out.len();
    out.extend(&line[at + wanted.len()..]);
    (out, Some(start..end))
}

/// The line as markup, with the match in bold.
pub fn marked(line: &str, found: Option<Range<usize>>) -> String {
    let safe = |text: &str| glib::markup_escape_text(text).to_string();
    match found {
        Some(at) => format!("{}<b>{}</b>{}", safe(&line[..at.start]), safe(&line[at.clone()]), safe(&line[at.end..])),
        None => safe(line),
    }
}

fn row(m: &Message, query: &str) -> gtk::ListBoxRow {
    let who = gtk::Label::new(Some(if m.outgoing { tr("You") } else { &m.sender_name }));
    who.set_xalign(0.0);
    who.set_hexpand(true);
    who.set_ellipsize(gtk::pango::EllipsizeMode::End);
    who.add_css_class("heading");
    let when = gtk::Label::new(Some(&format!("{}, {}", day_label(m.ts), clock(m.ts))));
    when.add_css_class("caption");
    when.add_css_class("dim-label");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top.append(&who);
    top.append(&when);
    let (line, found) = excerpt(text_of(m).unwrap_or_default(), query, BEFORE);
    let text = gtk::Label::new(None);
    text.set_markup(&marked(&line, found));
    text.set_xalign(0.0);
    text.set_wrap(true);
    text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    text.set_lines(2);
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.append(&top);
    content.append(&text);
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row
}

#[derive(Default)]
struct State {
    /// The account and the chat that is searched.
    place: Option<(String, String)>,
    query: String,
    back: Back,
    /// The ids of what was found, in the order of the rows.
    found: Vec<String>,
    /// Counts the searches: an answer to an earlier one is dropped.
    turn: u64,
}

pub struct ChatSearch {
    pub entry: gtk::SearchEntry,
    pub root: gtk::Stack,
    /// What is there when nothing was found.
    none: Empty,
    list: gtk::ListBox,
    client: Client,
    toast: Toast,
    state: RefCell<State>,
    me: Weak<ChatSearch>,
}

impl ChatSearch {
    /// `open` is told of the message that was chosen.
    pub fn new(client: Client, toast: Toast, open: impl Fn(&str) + 'static) -> Rc<ChatSearch> {
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some(tr("Search in this chat")));
        entry.set_hexpand(true);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("navigation-sidebar");
        list.set_valign(gtk::Align::Start);
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(860);
        clamp.set_child(Some(&list));
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_child(Some(&clamp));
        let none = Empty::new("edit-find-symbolic", "", None);
        let root = gtk::Stack::new();
        root.add_named(&gtk::Box::new(gtk::Orientation::Vertical, 0), Some("empty"));
        root.add_named(&none.scrolling(), Some("none"));
        root.add_named(&scroll, Some("found"));

        let this = Rc::new_cyclic(|me| ChatSearch {
            entry,
            root,
            none,
            list,
            client,
            toast,
            state: RefCell::default(),
            me: me.clone(),
        });
        let weak = this.me.clone();
        this.entry.connect_search_changed(move |entry| {
            if let Some(this) = weak.upgrade() {
                this.look_for(entry.text().trim());
            }
        });
        let weak = this.me.clone();
        this.list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let id = this.state.borrow().found.get(row.index() as usize).cloned();
            if let Some(id) = id {
                open(&id);
            }
        });
        let near = |adjustment: &gtk::Adjustment| {
            adjustment.value() + adjustment.page_size() >= adjustment.upper() - NEAR_END
        };
        let weak = this.me.clone();
        scroll.vadjustment().connect_value_changed(move |adjustment| {
            if let Some(this) = weak.upgrade().filter(|_| near(adjustment)) {
                this.ask();
            }
        });
        // A window higher than a page has nothing to scroll.
        let weak = this.me.clone();
        scroll.vadjustment().connect_changed(move |adjustment| {
            if let Some(this) = weak.upgrade().filter(|_| near(adjustment)) {
                this.ask();
            }
        });
        this
    }

    /// Begins to search a chat.
    pub fn start(&self, place: (String, String)) {
        self.stop();
        self.state.borrow_mut().place = Some(place);
        self.entry.grab_focus();
    }

    /// Forgets everything.
    pub fn stop(&self) {
        self.state.borrow_mut().place = None;
        self.entry.set_text("");
        self.look_for("");
    }

    /// The chat that is searched has another id now, and what was found in it
    /// may have others as well: it is looked for again.
    pub fn renamed(&self, place: (String, String)) {
        let query = {
            let mut st = self.state.borrow_mut();
            if st.place.is_none() {
                return;
            }
            st.place = Some(place);
            std::mem::take(&mut st.query)
        };
        self.look_for(&query);
    }

    fn look_for(&self, query: &str) {
        {
            let mut st = self.state.borrow_mut();
            if st.query == query && !query.is_empty() {
                return;
            }
            let (place, turn) = (st.place.take(), st.turn + 1);
            *st = State { place, turn, query: query.to_string(), ..State::default() };
        }
        self.list.remove_all();
        if query.is_empty() {
            self.root.set_visible_child_name("empty");
        }
        self.ask();
    }

    /// Asks for the first or for the next page.
    fn ask(&self) {
        let (request, turn) = {
            let mut st = self.state.borrow_mut();
            let Some((account, chat)) = st.place.clone().filter(|_| !st.query.is_empty()) else { return };
            let Some((before, before_id)) = st.back.ask() else { return };
            let query = st.query.clone();
            let limit = paging::FOUND;
            (Request::SearchMessages { account, chat: Some(chat), query, before, before_id, limit }, st.turn)
        };
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let Some(this) = weak.upgrade().filter(|this| this.state.borrow().turn == turn) else { return };
            match reply {
                Ok(Reply::Messages { messages, more }) => this.show(&messages, more),
                Ok(_) => this.state.borrow_mut().back.end(),
                Err(e) => {
                    // Asked for again by the next letter or by scrolling.
                    this.state.borrow_mut().back.failed();
                    (this.toast)(explain(&e, "Could not search"));
                }
            }
        });
    }

    fn show(&self, messages: &[Message], more: bool) {
        let (query, none) = {
            let mut st = self.state.borrow_mut();
            st.back.took(messages, more);
            st.found.extend(messages.iter().map(|m| m.id.clone()));
            (st.query.clone(), st.found.is_empty())
        };
        for m in messages {
            self.list.append(&row(m, &query));
        }
        self.none.set_title(&trf("Nothing found for “{}”", &query));
        self.root.set_visible_child_name(if none { "none" } else { "found" });
    }

    /// Messages of the chat have changed: a deletion for everyone and an edit
    /// are told like this.
    pub fn messages(&self, messages: &[Message]) {
        let (query, found) = {
            let st = self.state.borrow();
            (st.query.clone(), st.found.clone())
        };
        for id in found {
            match fate(&id, messages, &query) {
                Fate::Same => {}
                Fate::Gone => self.forget(&id),
                Fate::Told(m) => {
                    let at = self.state.borrow().found.iter().position(|found| *found == id).map(|at| at as i32);
                    if let Some((at, old)) = at.and_then(|at| Some((at, self.list.row_at_index(at)?))) {
                        self.list.remove(&old);
                        self.list.insert(&row(m, &query), at);
                    }
                }
            }
        }
    }

    /// A message was deleted.
    pub fn forget(&self, id: &str) {
        let at = self.state.borrow().found.iter().position(|found| found == id);
        let Some(at) = at else { return };
        let none = {
            let mut st = self.state.borrow_mut();
            st.found.remove(at);
            st.found.is_empty()
        };
        if let Some(row) = self.list.row_at_index(at as i32) {
            self.list.remove(&row);
        }
        if none {
            self.root.set_visible_child_name("none");
            // There may be more that was not asked for yet.
            self.ask();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, query: &str) -> (String, String) {
        let (line, at) = excerpt(text, query, BEFORE);
        let hit = at.map(|at| line[at].to_string()).unwrap_or_default();
        (line, hit)
    }

    #[test]
    fn a_line_shows_the_match_wherever_it_is() {
        assert_eq!(found("See you at 8", "YOU"), ("See you at 8".into(), "you".into()));
        // Several lines are one, and the match may go across two.
        assert_eq!(found("See\n  you at 8", "see you"), ("See you at 8".into(), "See you".into()));
        assert_eq!(found("La CANCIÓN de los niños", "canción"), ("La CANCIÓN de los niños".into(), "CANCIÓN".into()));
        let far = format!("{} the end is here", "word ".repeat(40));
        let (line, hit) = found(&far, "end");
        assert!(line.starts_with('…') && line.chars().count() < 60, "{line}");
        assert_eq!(hit, "end");
        // One long word is cut where it has to be.
        let (line, hit) = found(&format!("{}end", "x".repeat(100)), "end");
        assert_eq!((line.chars().count(), hit.as_str()), (1 + BEFORE + 3, "end"));
        // A letter that grows in lower case moves nothing.
        assert_eq!(found("İİİ end", "end").1, "end");
    }

    #[test]
    fn a_text_without_the_match_is_shown_from_its_start() {
        assert_eq!(found("See you", "nothing"), ("See you".into(), String::new()));
        assert_eq!(found("See you", ""), ("See you".into(), String::new()));
        assert_eq!(found("", "x"), (String::new(), String::new()));
    }

    #[test]
    fn what_is_written_is_no_markup() {
        let (line, at) = excerpt("<b>a & b</b>", "a &", BEFORE);
        assert_eq!(marked(&line, at), "&lt;b&gt;<b>a &amp;</b> b&lt;/b&gt;");
        assert_eq!(marked("<i>", None), "&lt;i&gt;");
    }
}
