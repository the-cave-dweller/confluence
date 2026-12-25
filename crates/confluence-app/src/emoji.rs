//! Every emoji there is, by groups, to write with. The table is the one of the
//! other interface, so that both have the same ones, found by the same words.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::LazyLock;

use gtk::glib;
use gtk::prelude::*;

use crate::i18n::{spanish, tr};
use crate::search::fold;

/// Lines with a sign, a plus when it is of somebody, and what it is called in
/// English and in Spanish. A line that begins with `#` begins a group.
const TABLE: &str = include_str!("../../../qt/emoji.txt");

/// The groups, with their names and icons.
const GROUPS: [(&str, &str, &str); 9] = [
    ("smileys", "Smileys", "emoji-people-symbolic"),
    ("people", "People", "emoji-body-symbolic"),
    ("nature", "Animals and nature", "emoji-nature-symbolic"),
    ("food", "Food and drink", "emoji-food-symbolic"),
    ("travel", "Travel and places", "emoji-travel-symbolic"),
    ("activities", "Activities", "emoji-activities-symbolic"),
    ("objects", "Objects", "emoji-objects-symbolic"),
    ("symbols", "Symbols", "emoji-symbols-symbolic"),
    ("flags", "Flags", "emoji-flags-symbolic"),
];

struct Emoji {
    sign: &'static str,
    /// Its place in `GROUPS`.
    group: usize,
    english: &'static str,
    spanish: &'static str,
    /// The words it is found by, as `fold` leaves them.
    words: Vec<String>,
}

static EMOJI: LazyLock<Vec<Emoji>> = LazyLock::new(|| read(TABLE));

fn read(table: &'static str) -> Vec<Emoji> {
    let mut group = None;
    let mut out = Vec::new();
    for line in table.lines() {
        let Some((sign, names)) = line.split_once(' ') else { continue };
        if sign == "#" {
            group = GROUPS.iter().position(|(id, ..)| *id == names);
            continue;
        }
        let Some(group) = group else { continue };
        let (english, spanish) = names.split_once('|').unwrap_or((names, names));
        let words = fold(names).split([' ', '|']).filter(|word| !word.is_empty()).map(str::to_string).collect();
        out.push(Emoji { sign: sign.trim_end_matches('+'), group, english, spanish, words });
    }
    out
}

/// The places in the table of those of a group or, when something is looked for,
/// of those with a word that begins like each of the ones written.
fn found(group: usize, query: &str) -> Vec<usize> {
    let query = fold(query);
    let wanted: Vec<&str> = query.split_whitespace().collect();
    let is_it = |one: &Emoji| match wanted.as_slice() {
        [] => one.group == group,
        wanted => wanted.iter().all(|word| one.words.iter().any(|own| own.starts_with(word))),
    };
    (0..EMOJI.len()).filter(|at| is_it(&EMOJI[*at])).collect()
}

/// The groups and the emoji of one of them. One that is chosen goes to
/// `picked`.
pub struct EmojiGrid {
    pub root: gtk::Box,
    groups: gtk::Box,
    pages: gtk::Stack,
    list: gtk::StringList,
    view: gtk::GridView,
    group: Cell<usize>,
    query: RefCell<String>,
}

impl EmojiGrid {
    pub fn new(picked: impl Fn(&str) + 'static) -> Rc<EmojiGrid> {
        let list = gtk::StringList::new(&[]);
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let sign = gtk::Label::new(None);
            sign.add_css_class("emoji");
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(Some(&sign));
            }
        });
        factory.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let sign = item.item().and_downcast::<gtk::StringObject>().map(|sign| sign.string()).unwrap_or_default();
            if let Some(label) = item.child().and_downcast::<gtk::Label>() {
                label.set_text(&sign);
            }
            let known = EMOJI.iter().find(|one| one.sign == sign);
            item.set_accessible_label(known.map_or("", |one| if spanish() { one.spanish } else { one.english }));
        });
        let view = gtk::GridView::new(Some(gtk::NoSelection::new(Some(list.clone()))), Some(factory));
        view.set_min_columns(6);
        view.set_max_columns(24);
        view.set_single_click_activate(true);
        view.add_css_class("emoji-grid");
        let chosen = list.clone();
        view.connect_activate(move |_, at| {
            if let Some(sign) = chosen.string(at) {
                picked(&sign);
            }
        });
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_vexpand(true);
        scroll.set_child(Some(&view));
        let nothing = gtk::Label::new(Some(tr("No results")));
        nothing.add_css_class("dim-label");
        let pages = gtk::Stack::new();
        pages.add_named(&scroll, Some("grid"));
        pages.add_named(&nothing, Some("nothing"));

        let groups = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        groups.set_homogeneous(true);
        groups.add_css_class("emoji-groups");
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&groups);
        root.append(&pages);
        let this = Rc::new(EmojiGrid { root, groups, pages, list, view, group: Cell::new(0), query: RefCell::default() });
        let mut first: Option<gtk::ToggleButton> = None;
        for (at, (_, name, icon)) in GROUPS.into_iter().enumerate() {
            let button = gtk::ToggleButton::new();
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(tr(name)));
            button.add_css_class("flat");
            button.set_group(first.as_ref());
            button.set_active(at == 0);
            let weak = Rc::downgrade(&this);
            button.connect_toggled(move |button| {
                if let Some(this) = weak.upgrade().filter(|_| button.is_active()) {
                    this.group.set(at);
                    this.fill();
                }
            });
            this.groups.append(&button);
            first.get_or_insert(button);
        }
        this
    }

    /// Shows those with these words, or those of the group when there are none.
    pub fn look_for(&self, query: &str) {
        if self.list.n_items() > 0 && *self.query.borrow() == query {
            return;
        }
        *self.query.borrow_mut() = query.to_string();
        self.groups.set_visible(query.trim().is_empty());
        self.fill();
    }

    fn fill(&self) {
        let signs: Vec<&str> = found(self.group.get(), &self.query.borrow()).into_iter().map(|at| EMOJI[at].sign).collect();
        self.list.splice(0, self.list.n_items(), &signs);
        self.pages.set_visible_child_name(if signs.is_empty() { "nothing" } else { "grid" });
        if !signs.is_empty() {
            let view = self.view.clone();
            // Once it has them.
            glib::idle_add_local_once(move || {
                if view.model().is_some_and(|model| model.n_items() > 0) {
                    view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_has_its_emoji() {
        assert!(EMOJI.len() > 900, "{}", EMOJI.len());
        for (group, (id, ..)) in GROUPS.iter().enumerate() {
            assert!(found(group, "").len() > 20, "{id}");
        }
        let signs = |group| found(group, "").into_iter().map(|at| EMOJI[at].sign).collect::<Vec<_>>();
        assert_eq!(signs(0)[0], "😀");
        assert!(signs(8).contains(&"🏁"));
        // The mark of one of somebody is no part of it.
        assert!(EMOJI.iter().all(|one| !one.sign.contains('+') && !one.words.is_empty() && !one.spanish.is_empty()));
        let mut once: Vec<&str> = EMOJI.iter().map(|one| one.sign).collect();
        once.sort_unstable();
        once.dedup();
        assert_eq!(once.len(), EMOJI.len(), "one is there twice");
    }

    #[test]
    fn a_word_of_either_language_finds_them() {
        let signs = |query| found(0, query).into_iter().map(|at| EMOJI[at].sign).collect::<Vec<_>>();
        assert!(signs("angel").contains(&"😇") && signs("ÁNGEL").contains(&"😇"));
        assert!(signs("  tears joy ").contains(&"😂"));
        assert!(signs("lágr").contains(&"😂") && signs("lagr").contains(&"😂"));
        // All of the words, and each from its beginning.
        assert!(!signs("joy angel").contains(&"😂") && !signs("ears").contains(&"😂"));
        assert!(signs("xyzzy").is_empty());
    }
}
