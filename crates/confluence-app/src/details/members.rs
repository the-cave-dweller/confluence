//! Who is in a group, on the page about it, and what can be done with each of
//! them.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, graphene};
use confluence_core::ipc::feature;
use confluence_core::model::*;

use super::may;
use crate::i18n::{tr, trf2, trn};
use crate::motion;
use crate::search::{fold, wanted};
use crate::sheet;

/// From so many members on there is a field to look for one.
const MANY: usize = 20;
const FACE: i32 = 40;

/// Something to do with a member.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    /// Write to them alone.
    Message,
    MakeAdmin,
    NoAdmin,
    Remove,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::Message => tr("Message"),
            Act::MakeAdmin => tr("Make admin"),
            Act::NoAdmin => tr("Remove as admin"),
            Act::Remove => tr("Remove from the group"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Act::Message => "confluence-chat-symbolic",
            Act::MakeAdmin => "starred-symbolic",
            Act::NoAdmin => "non-starred-symbolic",
            Act::Remove => "list-remove-symbolic",
        }
    }
}

/// What somebody is in a group. An older service only says who is an admin.
fn role(member: &Member) -> MemberRole {
    match member.role {
        MemberRole::Member if member.admin => MemberRole::Admin,
        role => role,
    }
}

/// What to say of them beside their name.
fn mark(member: &Member) -> Option<&'static str> {
    match role(member) {
        MemberRole::Owner => Some(tr("Owner")),
        MemberRole::Admin => Some(tr("Admin")),
        _ => None,
    }
}

/// What can be done with a member, in the order of the menu: nothing with
/// oneself, nor with the owner. `has` is whether the service has a feature.
pub fn acts(account: &Account, chat: &Chat, member: &Member, has: impl Fn(&str) -> bool) -> Vec<Act> {
    let role = role(member);
    if member.me || role == MemberRole::Owner {
        return Vec::new();
    }
    let may = |cap| may(account, chat, cap, &has);
    let inside = matches!(role, MemberRole::Member | MemberRole::Admin | MemberRole::Restricted);
    [
        (Act::Message, has(feature::CONTACTS) && account.features.contacts),
        (Act::MakeAdmin, role == MemberRole::Member && may(cap::ADMIN_ROLES)),
        (Act::NoAdmin, role == MemberRole::Admin && may(cap::ADMIN_ROLES)),
        (Act::Remove, inside && may(cap::ADMIN_REMOVE)),
    ]
    .into_iter()
    .filter_map(|(act, there)| there.then_some(act))
    .collect()
}

/// How many there are in all, where only some of them are listed: `here` is how
/// many. A list that nobody gives is not one that is cut short.
fn partly(here: usize, count: Option<usize>) -> Option<usize> {
    count.filter(|count| here > 0 && *count > here)
}

/// Whether what was written, as `wanted` gives it, is found in a member.
fn matches(member: &Member, wanted: &str) -> bool {
    let name = if member.me { tr("You") } else { &member.name };
    [Some(name), Some(&member.name), member.detail.as_deref()].into_iter().flatten().any(|text| fold(text).contains(wanted))
}

struct Row {
    row: adw::ActionRow,
    face: adw::Avatar,
    /// The file the picture came from.
    picture: Option<String>,
    mark: gtk::Label,
    /// Turns while the service is asked something about them.
    busy: adw::Bin,
    member: Member,
    acts: Vec<Act>,
}

impl Row {
    fn new() -> Row {
        let row = adw::ActionRow::new();
        // Names are no markup.
        row.set_use_markup(false);
        row.set_title_lines(1);
        row.set_subtitle_lines(1);
        let face = adw::Avatar::new(FACE, None, true);
        row.add_prefix(&face);
        let mark = gtk::Label::new(None);
        mark.add_css_class("list-tag");
        mark.set_valign(gtk::Align::Center);
        let busy = adw::Bin::new();
        busy.set_valign(gtk::Align::Center);
        busy.set_visible(false);
        row.add_suffix(&mark);
        row.add_suffix(&busy);
        Row { row, face, picture: None, mark, busy, member: Member::default(), acts: Vec::new() }
    }

    fn show(&mut self, member: &Member, acts: Vec<Act>) {
        let name = if member.me { tr("You") } else { &member.name };
        self.row.set_title(name);
        let detail = member.detail.as_deref().filter(|detail| !member.me && *detail != member.name);
        self.row.set_subtitle(detail.unwrap_or_default());
        self.face.set_text(Some(&member.name));
        if self.picture != member.avatar {
            let texture = member.avatar.as_deref().and_then(|path| gdk::Texture::from_filename(path).ok());
            self.face.set_custom_image(texture.as_ref());
            self.picture = member.avatar.clone();
        }
        let said = mark(member);
        self.mark.set_text(said.unwrap_or_default());
        self.mark.set_visible(said.is_some());
        self.member = member.clone();
        self.acts = acts;
        self.dress();
    }

    fn is_busy(&self) -> bool {
        self.busy.child().is_some()
    }

    fn dress(&self) {
        self.row.set_activatable(!self.acts.is_empty() && !self.is_busy());
    }

    fn set_busy(&self, busy: bool) {
        // A new one each time: a spinner that was out of sight for a while does
        // not draw anything any more.
        self.busy.set_child(busy.then(|| motion::busy(16)).as_ref());
        self.busy.set_visible(busy);
        self.dress();
    }
}

type Told = Rc<dyn Fn(&Member, Act)>;

pub struct Members {
    pub root: gtk::Box,
    heading: gtk::Label,
    search: gtk::SearchEntry,
    list: gtk::ListBox,
    /// The way to bring somebody in.
    add: adw::ActionRow,
    /// Not all of them are here.
    note: gtk::Label,
    rows: RefCell<Vec<Row>>,
    wanted: RefCell<String>,
    adds: Cell<bool>,
    on_act: Told,
    me: Weak<Members>,
}

impl Members {
    /// `add` is called to bring somebody in, and `on_act` for what is done with
    /// a member.
    pub fn new(add: impl Fn() + 'static, on_act: impl Fn(&Member, Act) + 'static) -> Rc<Members> {
        let heading = gtk::Label::new(None);
        heading.add_css_class("heading");
        heading.set_xalign(0.0);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(tr("Search members")));
        let adds = adw::ActionRow::new();
        adds.set_title(tr("Add members"));
        adds.set_activatable(true);
        let icon = gtk::Image::from_icon_name("list-add-symbolic");
        icon.add_css_class("archive-face");
        icon.set_size_request(FACE, FACE);
        icon.set_valign(gtk::Align::Center);
        adds.add_prefix(&icon);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        list.append(&adds);
        let none = gtk::Label::new(Some(tr("No results")));
        none.add_css_class("dim-label");
        none.set_margin_top(12);
        none.set_margin_bottom(12);
        list.set_placeholder(Some(&none));
        let note = gtk::Label::new(None);
        note.set_xalign(0.0);
        note.set_wrap(true);
        for class in ["caption", "dim-label"] {
            note.add_css_class(class);
        }
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.append(&heading);
        root.append(&search);
        root.append(&list);
        root.append(&note);

        let this = Rc::new_cyclic(|me| Members {
            root,
            heading,
            search,
            list,
            add: adds,
            note,
            rows: RefCell::default(),
            wanted: RefCell::default(),
            adds: Cell::new(false),
            on_act: Rc::new(on_act),
            me: me.clone(),
        });
        let weak = this.me.clone();
        this.list.set_filter_func(move |row| weak.upgrade().is_none_or(|this| this.is_shown(row)));
        let weak = this.me.clone();
        this.search.connect_search_changed(move |search| {
            if let Some(this) = weak.upgrade() {
                *this.wanted.borrow_mut() = wanted(&search.text());
                this.list.invalidate_filter();
            }
        });
        let weak = this.me.clone();
        this.search.connect_stop_search(move |search| {
            // With nothing in it, what it is in closes.
            if weak.upgrade().is_some() && !search.text().is_empty() {
                search.set_text("");
            } else {
                sheet::dismiss(search);
            }
        });
        let weak = this.me.clone();
        this.list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            if *row == *this.add.upcast_ref::<gtk::ListBoxRow>() {
                return add();
            }
            // Under the row, as nobody says where it was touched.
            let at = row.compute_bounds(&this.root).map(|place| (place.x() + place.width() / 2.0, place.y() + place.height()));
            if let Some((x, y)) = at {
                this.menu(row, (f64::from(x), f64::from(y)));
            }
        });
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        let weak = this.me.clone();
        right_click.connect_pressed(move |_, _, x, y| {
            let Some(this) = weak.upgrade() else { return };
            let at = this.list.compute_point(&this.root, &graphene::Point::new(x as f32, y as f32));
            if let (Some(row), Some(at)) = (this.list.row_at_y(y as i32), at) {
                this.menu(&row, (f64::from(at.x()), f64::from(at.y())));
            }
        });
        this.list.add_controller(right_click);
        this
    }

    fn is_shown(&self, row: &gtk::ListBoxRow) -> bool {
        let wanted = self.wanted.borrow();
        if *row == *self.add.upcast_ref::<gtk::ListBoxRow>() {
            return self.adds.get() && wanted.is_empty();
        }
        let rows = self.rows.borrow();
        rows.iter().find(|r| *r.row.upcast_ref::<gtk::ListBoxRow>() == *row).is_none_or(|row| matches(&row.member, &wanted))
    }

    /// Opens the menu of a member, at a point of all this: a row may go while it
    /// is open.
    fn menu(&self, row: &gtk::ListBoxRow, at: (f64, f64)) {
        let found = {
            let rows = self.rows.borrow();
            let row = rows.iter().find(|r| *r.row.upcast_ref::<gtk::ListBoxRow>() == *row).filter(|row| !row.is_busy());
            row.map(|row| (row.member.clone(), row.acts.clone()))
        };
        let Some((member, acts)) = found.filter(|(_, acts)| !acts.is_empty()) else { return };
        let column = sheet::column();
        for act in acts {
            let line = sheet::row(act.icon(), act.label());
            if act == Act::Remove {
                line.add_css_class("error");
            }
            let (told, member) = (self.on_act.clone(), member.clone());
            line.connect_clicked(move |line| {
                sheet::dismiss(line);
                told(&member, act);
            });
            column.append(&line);
        }
        sheet::open(&self.root, Some(at), column.upcast_ref(), || {});
    }

    /// Shows who there is: `count` in all, as far as that is known. `adds` is
    /// whether somebody can be brought in, and `acts` what can be done with a
    /// member.
    pub fn show(&self, members: &[Member], count: Option<u32>, adds: bool, acts: impl Fn(&Member) -> Vec<Act>) {
        let count = count.map(|count| count as usize).filter(|count| *count > 0);
        self.heading.set_text(&count.map_or_else(|| tr("Members").to_string(), |count| trn("1 member", "{} members", count)));
        let partly = partly(members.len(), count);
        if let Some(count) = partly {
            self.note.set_text(&trf2("Showing {} of {} members", &members.len().to_string(), &count.to_string()));
        }
        self.note.set_visible(partly.is_some());
        self.search.set_visible(members.len() >= MANY);
        if members.len() < MANY && !self.search.text().is_empty() {
            self.search.set_text("");
        }
        self.adds.set(adds);
        self.place(members, acts);
        self.list.set_visible(adds || !members.is_empty());
        self.list.invalidate_filter();
    }

    /// Puts the rows in the order of the members. Those that are there stay, and
    /// with them what has the focus.
    fn place(&self, members: &[Member], acts: impl Fn(&Member) -> Vec<Act>) {
        let mut before = std::mem::take(&mut *self.rows.borrow_mut());
        let mut focused = None;
        for (at, row) in before.iter().enumerate() {
            if !members.iter().any(|m| m.id == row.member.id) {
                if row.row.has_focus() {
                    focused = Some(at);
                }
                self.list.remove(&row.row);
            }
        }
        before.retain(|row| members.iter().any(|m| m.id == row.member.id));
        let mut rows: Vec<Row> = Vec::with_capacity(members.len());
        for (at, member) in members.iter().enumerate() {
            let there = before.iter().position(|row| row.member.id == member.id).map(|at| before.remove(at));
            let mut row = there.unwrap_or_else(Row::new);
            row.show(member, acts(member));
            // After the one that adds.
            let place = at as i32 + 1;
            if row.row.parent().is_none() {
                self.list.insert(&row.row, place);
            } else if row.row.index() != place {
                let held = row.row.has_focus();
                self.list.remove(&row.row);
                self.list.insert(&row.row, place);
                if held {
                    row.row.grab_focus();
                }
            }
            rows.push(row);
        }
        // The next one takes the focus of one that is gone.
        if let Some(row) = focused.and_then(|at| rows.get(at.min(rows.len().saturating_sub(1)))) {
            row.row.grab_focus();
        }
        *self.rows.borrow_mut() = rows;
    }

    /// The service is asked something about a member, or has answered.
    pub fn set_busy(&self, id: &str, busy: bool) {
        if let Some(row) = self.rows.borrow().iter().find(|row| row.member.id == id) {
            row.set_busy(busy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::account;

    const FEATURES: [&str; 2] = [feature::CAPS, feature::CONTACTS];

    fn able() -> Account {
        Account { features: Features { contacts: true, ..Features::default() }, ..account("a", Protocol::Whatsapp) }
    }

    fn group(caps: &[&str]) -> Chat {
        Chat { account: "a".into(), id: "g".into(), kind: ChatKind::Group, caps: Some(caps.iter().map(|c| c.to_string()).collect()), ..Chat::default() }
    }

    fn member(role: MemberRole) -> Member {
        Member { id: "ana".into(), name: "Ana".into(), role, ..Member::default() }
    }

    fn of(chat: &Chat, member: &Member, features: &[&str]) -> Vec<Act> {
        acts(&able(), chat, member, |name| features.contains(&name))
    }

    #[test]
    fn each_act_with_a_member_has_its_gate() {
        use Act::*;
        let all = group(&[cap::ADMIN_ROLES, cap::ADMIN_REMOVE, cap::ADMIN_ADD]);
        assert_eq!(of(&all, &member(MemberRole::Member), &FEATURES), [Message, MakeAdmin, Remove]);
        assert_eq!(of(&all, &member(MemberRole::Admin), &FEATURES), [Message, NoAdmin, Remove]);
        assert_eq!(of(&all, &member(MemberRole::Restricted), &FEATURES), [Message, Remove]);
        // Those who are not in it.
        for role in [MemberRole::Banned, MemberRole::Invited, MemberRole::Requested, MemberRole::Left] {
            assert_eq!(of(&all, &member(role), &FEATURES), [Message], "{role:?}");
        }
        let ana = member(MemberRole::Member);
        assert_eq!(of(&group(&[cap::ADMIN_ROLES]), &ana, &FEATURES), [Message, MakeAdmin]);
        assert_eq!(of(&group(&[cap::ADMIN_REMOVE]), &ana, &FEATURES), [Message, Remove]);
        assert_eq!(of(&group(&[]), &ana, &FEATURES), [Message]);
        assert_eq!(of(&group(&[cap::ADMIN_ADD, cap::ADMIN_NAME, cap::ADMIN_DESCRIPTION]), &ana, &FEATURES), [Message]);
        // What the service lacks.
        assert_eq!(of(&all, &ana, &[feature::CONTACTS]), [Message]);
        assert_eq!(of(&all, &ana, &[feature::CAPS]), [MakeAdmin, Remove]);
        assert_eq!(of(&all, &ana, &[]), []);
        // And what the account does.
        assert_eq!(acts(&account("a", Protocol::Whatsapp), &group(&[]), &ana, |_| true), []);
    }

    #[test]
    fn nothing_is_done_to_oneself_nor_to_the_owner() {
        let all = group(&[cap::ADMIN_ROLES, cap::ADMIN_REMOVE]);
        for role in [MemberRole::Member, MemberRole::Admin, MemberRole::Owner] {
            assert_eq!(of(&all, &Member { me: true, ..member(role) }, &FEATURES), [], "{role:?}");
        }
        assert_eq!(of(&all, &member(MemberRole::Owner), &FEATURES), []);
        assert_eq!(of(&all, &Member { admin: true, ..member(MemberRole::Owner) }, &FEATURES), []);
    }

    #[test]
    fn the_owner_and_the_admins_have_a_mark() {
        assert_eq!(mark(&member(MemberRole::Owner)), Some(tr("Owner")));
        assert_eq!(mark(&member(MemberRole::Admin)), Some(tr("Admin")));
        assert_eq!(mark(&member(MemberRole::Member)), None);
        assert_eq!(mark(&member(MemberRole::Restricted)), None);
        // As an older service says it.
        assert_eq!(mark(&Member { admin: true, ..member(MemberRole::Member) }), Some(tr("Admin")));
    }

    #[test]
    fn a_list_that_is_cut_short_says_so() {
        assert_eq!(partly(200, Some(1284)), Some(1284));
        assert_eq!(partly(3, Some(3)), None);
        assert_eq!(partly(3, Some(2)), None);
        assert_eq!(partly(3, None), None);
        // As in a channel, which says how many there are and not who.
        assert_eq!(partly(0, Some(5210)), None);
    }

    #[test]
    fn a_member_is_found_by_name_and_by_number() {
        let elena = Member { name: "Élena Brandt".into(), detail: Some("+49 30 555 0100".into()), ..member(MemberRole::Member) };
        for query in ["elena", "BRANDT", "Élena b", "555 01", ""] {
            assert!(matches(&elena, &wanted(query)), "{query:?}");
        }
        assert!(!matches(&elena, &wanted("ana")));
        let me = Member { me: true, name: "Demo".into(), ..member(MemberRole::Member) };
        assert!(matches(&me, &wanted(tr("You"))) && matches(&me, &wanted("demo")) && !matches(&me, &wanted("elena")));
    }
}
