//! The page about a chat: who it is or who is in it, over which network, what
//! can be set for it, and at its end what loses something. What is not known of
//! a chat, or is not possible with it, is not there.

mod adding;
mod line;
mod members;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::*;
use confluence_core::rights::allows;

use crate::ask::{self, Question};
use crate::chat_menu::{self, Choice, Entry};
use crate::chat_view::head;
use crate::client::Client;
use crate::explain::explain;
use crate::i18n::{tr, tr_dyn, trf};
use crate::toasts::{self, Toast};
use crate::network;

use adding::Adding;
use line::Line;
use members::{Act, Members};

const FACE: i32 = 96;
/// Width of what is on the page, at most.
const WIDTH: i32 = 480;

/// A chat, by its account and its id.
type Place = (String, String);

/// A part of the page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    /// What a group is about.
    Topic,
    /// What somebody says of themselves.
    About,
    /// The number, the name or the address somebody is known by.
    Address,
    /// Whether they are there.
    Presence,
    Media,
    Mute,
    Keep,
    Search,
    Members,
    /// What loses something.
    Danger,
}

/// Whether there is a page about the chats of an account.
pub fn offered(account: &Account, has: impl Fn(&str) -> bool) -> bool {
    has(feature::DETAILS) && account.features.details
}

/// Whether something that is done to a group is possible. Not from outside.
fn may(account: &Account, chat: &Chat, cap: &str, has: impl Fn(&str) -> bool) -> bool {
    let inside = chat.kind != ChatKind::Direct && chat.membership == Membership::Member;
    has(feature::CAPS) && inside && allows(account, chat, cap)
}

/// The parts of the page about a chat, in their order. `details` is what the
/// service knows of it so far, and `has` whether that has a feature.
pub fn sections(account: &Account, chat: &Chat, details: Option<&ChatDetails>, has: impl Fn(&str) -> bool) -> Vec<Section> {
    let direct = chat.kind == ChatKind::Direct;
    let may = |cap| may(account, chat, cap, &has);
    let said = |text: Option<&String>| text.is_some_and(|text| !text.trim().is_empty());
    let topic = said(details.and_then(|details| details.topic.as_ref()));
    let address = said(details.and_then(|details| details.address.as_ref()));
    let there = details.is_some_and(|details| head::presence(chat, details).is_some());
    let people = details.is_some_and(|details| !details.members.is_empty()) || there;
    [
        (Section::Topic, !direct && details.is_some() && (topic || may(cap::ADMIN_DESCRIPTION))),
        (Section::Address, direct && address),
        (Section::About, direct && topic),
        (Section::Presence, direct && there),
        (Section::Media, has(feature::SEARCH)),
        (Section::Mute, has(feature::MUTE)),
        (Section::Keep, has(feature::STORAGE)),
        (Section::Search, has(feature::SEARCH)),
        (Section::Members, !direct && details.is_some() && (people || may(cap::ADMIN_ADD))),
        (Section::Danger, !chat_menu::danger(account, chat, &has).is_empty()),
    ]
    .into_iter()
    .filter_map(|(section, there)| there.then_some(section))
    .collect()
}

/// Whether an address is a number to call, however it is written.
fn is_number(address: &str) -> bool {
    let digits = address.chars().filter(char::is_ascii_digit).count();
    digits >= 3 && address.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || "+-./()".contains(c))
}

/// What the network refused of something that was asked for several, each with
/// its reason. `name` gives what somebody is called, by their id.
fn refusals(result: &AdminResult, name: impl Fn(&str) -> Option<String>) -> Option<String> {
    let line = |(id, reason): &(String, String)| match name(id) {
        Some(name) => format!("{name}: {}", tr_dyn(reason)),
        None => tr_dyn(reason),
    };
    (!result.refused.is_empty()).then(|| result.refused.iter().map(line).collect::<Vec<_>>().join("\n"))
}

/// Has the service do something with a group.
async fn administer(client: &Client, place: &Place, action: AdminAction) -> anyhow::Result<AdminResult> {
    let (account, chat) = place.clone();
    match client.request(Request::Administer { account, chat, action }).await? {
        Reply::Admin { result } => Ok(result),
        _ => Ok(AdminResult::default()),
    }
}

/// What the page needs from what it is in.
pub enum Want {
    /// The media of the chat.
    Media,
    /// To search in its messages.
    Search,
    /// An entry of the menu of the chat, with the question it may have.
    Do(Choice),
    /// To know again who is there: something of it changed.
    Again,
    /// To take this away too when the messages are to be seen, or when the user
    /// is not in the group any more.
    Sheet(adw::Dialog),
    /// Another conversation.
    Open(Box<Chat>),
    /// To go.
    Close,
}

#[derive(Default)]
struct State {
    accounts: Vec<Account>,
    chat: Chat,
    details: Option<ChatDetails>,
    /// The entries at the end.
    danger: Vec<Entry>,
    /// The file the picture came from.
    picture: Option<String>,
    /// Whether the service has what is done with members.
    able: [bool; 2],
}

impl State {
    fn account(&self) -> Option<&Account> {
        self.accounts.iter().find(|account| account.id == self.chat.account)
    }

    fn place(&self) -> Place {
        (self.chat.account.clone(), self.chat.id.clone())
    }
}

pub struct Details {
    pub root: adw::ToolbarView,
    /// Takes it away where nothing else does.
    close: gtk::Button,
    scroll: gtk::ScrolledWindow,
    /// Texts for the user, over the page.
    pub toast: Toast,
    client: Client,
    face: adw::Avatar,
    name: Rc<Line>,
    /// The network and the account.
    connection: gtk::Box,
    network: gtk::Image,
    through: gtk::Label,
    facts: gtk::ListBox,
    topic: Rc<Line>,
    about: gtk::Label,
    address: gtk::Label,
    address_caption: gtk::Label,
    presence: gtk::Label,
    acts: gtk::ListBox,
    media: adw::ActionRow,
    mute: adw::ActionRow,
    keep: adw::SwitchRow,
    search: adw::ActionRow,
    members: Rc<Members>,
    danger: gtk::ListBox,
    /// Set while the program itself turns the switch.
    filling: Cell<bool>,
    state: RefCell<State>,
    want: Box<dyn Fn(Want)>,
    me: Weak<Details>,
}

/// A text that goes on in more lines and can be marked to be copied.
fn text() -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_selectable(true);
    label
}

fn caption(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_ellipsize(pango::EllipsizeMode::End);
    for class in ["caption", "dim-label"] {
        label.add_css_class(class);
    }
    label
}

/// Adds something that is known of the chat to a list.
fn fact(list: &gtk::ListBox, caption: Option<&gtk::Label>, value: &impl IsA<gtk::Widget>) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.add_css_class("fact");
    if let Some(caption) = caption {
        content.append(caption);
    }
    content.append(value);
    let row = gtk::ListBoxRow::new();
    row.set_activatable(false);
    // What is in it takes the focus.
    row.set_focusable(false);
    row.set_child(Some(&content));
    list.append(&row);
}

/// Shows or hides the row that something is in.
fn show_row(inside: &impl IsA<gtk::Widget>, on: bool) {
    if let Some(row) = inside.ancestor(gtk::ListBoxRow::static_type()) {
        row.set_visible(on);
    }
}

fn boxed() -> gtk::ListBox {
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("boxed-list");
    list
}

/// A row that does something.
fn act(icon: &str, title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_activatable(true);
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    row
}

impl Details {
    /// `beneath` shows what there is to say once the page is gone, and `want`
    /// is told of what the page does not do by itself.
    pub fn new(client: Client, beneath: Toast, want: impl Fn(Want) + 'static) -> Rc<Details> {
        let face = adw::Avatar::new(FACE, None, true);
        face.set_halign(gtk::Align::Center);
        let name = Line::name(tr("Rename"));
        let network = gtk::Image::new();
        network.set_pixel_size(14);
        let through = gtk::Label::new(None);
        through.set_wrap(true);
        through.set_wrap_mode(pango::WrapMode::WordChar);
        through.set_justify(gtk::Justification::Center);
        let connection = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        connection.set_halign(gtk::Align::Center);
        connection.add_css_class("dim-label");
        connection.append(&network);
        connection.append(&through);
        let top = gtk::Box::new(gtk::Orientation::Vertical, 6);
        top.append(&face);
        top.append(&name.root);
        top.append(&connection);

        let facts = boxed();
        let topic = Line::text(tr("Describe"));
        fact(&facts, Some(&caption(tr("Topic"))), &topic.root);
        let (address, address_caption) = (text(), caption(tr("Number")));
        fact(&facts, Some(&address_caption), &address);
        let about = text();
        fact(&facts, None, &about);
        let presence = gtk::Label::new(None);
        presence.set_xalign(0.0);
        presence.set_ellipsize(pango::EllipsizeMode::End);
        fact(&facts, None, &presence);

        let acts = boxed();
        let media = act("folder-pictures-symbolic", tr("Media"));
        media.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let mute = act(chat_menu::icon(Entry::Mute), chat_menu::label(Entry::Mute));
        let keep = adw::SwitchRow::new();
        keep.set_title(tr("Keep the media of this conversation"));
        keep.add_prefix(&gtk::Image::from_icon_name("document-save-symbolic"));
        let search = act("edit-find-symbolic", tr("Search in this chat"));
        for row in [media.upcast_ref::<gtk::Widget>(), mute.upcast_ref(), keep.upcast_ref(), search.upcast_ref()] {
            acts.append(row);
        }
        let danger = boxed();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        content.add_css_class("details");
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(WIDTH);
        clamp.set_child(Some(&content));
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        // Where the focus is to begin with: on a text, that would be marked.
        scroll.set_focusable(true);
        scroll.set_child(Some(&clamp));
        let overlay = adw::ToastOverlay::new();
        overlay.set_child(Some(&scroll));
        let toast = toasts::over(&overlay, toasts::USUAL, beneath);
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(tr("Details"), "")));
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.set_tooltip_text(Some(tr("Close")));
        close.set_visible(false);
        header.pack_start(&close);
        let root = adw::ToolbarView::new();
        root.add_top_bar(&header);
        root.set_content(Some(&overlay));

        let this = Rc::new_cyclic(|me: &Weak<Details>| {
            let (adds, of) = (me.clone(), me.clone());
            let members = Members::new(
                move || {
                    if let Some(this) = adds.upgrade() {
                        this.add_members();
                    }
                },
                move |member, act| {
                    if let Some(this) = of.upgrade() {
                        this.do_with(member, act);
                    }
                },
            );
            Details {
                root,
                close,
                scroll,
                toast,
                client,
                face,
                name,
                connection,
                network,
                through,
                facts,
                topic,
                about,
                address,
                address_caption,
                presence,
                acts,
                media,
                mute,
                keep,
                search,
                members,
                danger,
                filling: Cell::new(false),
                state: RefCell::default(),
                want: Box::new(want),
                me: me.clone(),
            }
        });
        content.append(&top);
        content.append(&this.facts);
        content.append(&this.acts);
        content.append(&this.members.root);
        content.append(&this.danger);
        this.listen();
        this
    }

    fn listen(&self) {
        let weak = self.me.clone();
        self.close.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                (this.want)(Want::Close);
            }
        });
        for (row, search) in [(&self.media, false), (&self.search, true)] {
            let weak = self.me.clone();
            row.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    (this.want)(if search { Want::Search } else { Want::Media });
                }
            });
        }
        let weak = self.me.clone();
        self.mute.connect_activated(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.state.borrow().chat.muted {
                return (this.want)(Want::Do(Choice::Do(Entry::Unmute)));
            }
            chat_menu::ask_span(row, move |choice| (this.want)(Want::Do(choice)));
        });
        let weak = self.me.clone();
        self.keep.connect_active_notify(move |row| {
            if let Some(this) = weak.upgrade().filter(|this| !this.filling.get()) {
                this.keep_media(row.is_active());
            }
        });
        let weak = self.me.clone();
        self.name.on_save(move |name| {
            if let Some(this) = weak.upgrade() {
                this.change(name, false);
            }
        });
        let weak = self.me.clone();
        self.topic.on_save(move |text| {
            if let Some(this) = weak.upgrade() {
                this.change(text, true);
            }
        });
    }

    /// Whether it has a button of its own to go: beside a conversation nothing
    /// else takes it away.
    pub fn set_closes(&self, closes: bool) {
        self.close.set_visible(closes);
    }

    /// What is to have the focus when the page comes up.
    pub fn first(&self) -> &gtk::Widget {
        self.scroll.upcast_ref()
    }

    /// Shows a chat as it is now. `details` come a moment later than the rest.
    pub fn show(&self, chat: &Chat, accounts: &[Account], details: Option<&ChatDetails>) {
        let has = |feature: &str| self.client.has(feature);
        let (account, same_people) = {
            let mut st = self.state.borrow_mut();
            let before = std::mem::replace(
                &mut *st,
                State { accounts: accounts.to_vec(), chat: chat.clone(), details: details.cloned(), ..State::default() },
            );
            (st.danger, st.picture) = (before.danger, before.picture);
            st.able = [feature::CAPS, feature::CONTACTS].map(has);
            let same = st.details == before.details
                && st.able == before.able
                && st.accounts == before.accounts
                && (&st.chat.caps, st.chat.membership, &st.chat.id) == (&before.chat.caps, before.chat.membership, &before.chat.id);
            (st.account().cloned(), same)
        };
        let Some(account) = account else { return };
        let shown = sections(&account, chat, details, has);
        let there = |section| shown.contains(&section);

        self.face.set_text(Some(&chat.name));
        if self.state.borrow().picture != chat.avatar {
            let texture = chat.avatar.as_deref().and_then(|path| gdk::Texture::from_filename(path).ok());
            self.face.set_custom_image(texture.as_ref());
            self.state.borrow_mut().picture = chat.avatar.clone();
        }
        self.name.show(&chat.name);
        self.name.offer(may(&account, chat, cap::ADMIN_NAME, has));
        let connection = head::connection(chat, accounts);
        self.connection.set_visible(connection.is_some());
        if let Some((id, told)) = connection {
            self.network.set_icon_name(Some(network::icon_of(&id)));
            self.through.set_text(&told);
        }

        let said = details.and_then(|details| details.topic.as_deref()).unwrap_or_default().trim();
        self.topic.show(if there(Section::Topic) { said } else { "" });
        self.topic.offer(may(&account, chat, cap::ADMIN_DESCRIPTION, has));
        show_row(&self.topic.root, there(Section::Topic));
        self.about.set_text(if there(Section::About) { said } else { "" });
        show_row(&self.about, there(Section::About));
        let address = details.and_then(|details| details.address.as_deref()).unwrap_or_default();
        self.address.set_text(address);
        // The others say by themselves what they are.
        self.address_caption.set_visible(is_number(address));
        show_row(&self.address, there(Section::Address));
        self.presence.set_text(&details.and_then(|details| head::presence(chat, details)).unwrap_or_default());
        show_row(&self.presence, there(Section::Presence));
        self.facts.set_visible([Section::Topic, Section::About, Section::Address, Section::Presence].into_iter().any(there));

        self.media.set_visible(there(Section::Media));
        let mute = if chat.muted { Entry::Unmute } else { Entry::Mute };
        self.mute.set_title(chat_menu::label(mute));
        self.mute.set_visible(there(Section::Mute));
        self.fill_keep(chat.keep_media);
        self.keep.set_visible(there(Section::Keep));
        self.search.set_visible(there(Section::Search));
        self.acts.set_visible([Section::Media, Section::Mute, Section::Keep, Section::Search].into_iter().any(there));

        self.members.root.set_visible(there(Section::Members));
        if let Some(details) = details.filter(|_| there(Section::Members) && !same_people) {
            let adds = may(&account, chat, cap::ADMIN_ADD, has);
            let acts = |member: &Member| members::acts(&account, chat, member, has);
            self.members.show(&details.members, details.member_count, adds, acts);
        }
        self.show_danger(chat_menu::danger(&account, chat, has));
    }

    fn fill_keep(&self, keep: bool) {
        self.filling.set(true);
        self.keep.set_active(keep);
        self.filling.set(false);
    }

    fn show_danger(&self, entries: Vec<Entry>) {
        self.danger.set_visible(!entries.is_empty());
        if self.state.borrow().danger == entries {
            return;
        }
        let held = self.danger.focus_child().is_some();
        while let Some(row) = self.danger.row_at_index(0) {
            self.danger.remove(&row);
        }
        for entry in entries.iter().copied() {
            let row = act(chat_menu::icon(entry), chat_menu::label(entry));
            if chat_menu::is_destructive(entry) {
                row.add_css_class("error");
            }
            let weak = self.me.clone();
            row.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    (this.want)(Want::Do(Choice::Do(entry)));
                }
            });
            self.danger.append(&row);
        }
        if let Some(row) = self.danger.row_at_index(0).filter(|_| held) {
            row.grab_focus();
        }
        self.state.borrow_mut().danger = entries;
    }

    fn keep_media(&self, keep: bool) {
        let (account, chat) = self.state.borrow().place();
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            let Err(e) = client.request(Request::SetChatKeepMedia { account, chat, keep }).await else { return };
            toast(explain(&e, "Could not change the chat"));
            if let Some(this) = weak.upgrade() {
                let as_it_is = this.state.borrow().chat.keep_media;
                this.fill_keep(as_it_is);
            }
        });
    }

    /// Gives the group another name, or another topic.
    fn change(&self, text: String, topic: bool) {
        let place = self.state.borrow().place();
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            let action = if topic { AdminAction::Describe { text: text.clone() } } else { AdminAction::Rename { name: text.clone() } };
            let answer = administer(&client, &place, action).await;
            if let Err(e) = &answer {
                toast(explain(e, "Could not change the chat"));
            }
            let Some(this) = weak.upgrade() else { return };
            let line = if topic { &this.topic } else { &this.name };
            line.settle(answer.is_ok().then_some(text));
            if answer.is_ok() {
                (this.want)(Want::Again);
            }
        });
    }

    fn add_members(&self) {
        let (place, inside) = {
            let st = self.state.borrow();
            let members = st.details.iter().flat_map(|details| &details.members);
            let known = members.flat_map(|member| [Some(&member.id), member.detail.as_ref()]).flatten();
            (st.place(), known.filter(|known| !known.is_empty()).cloned().collect())
        };
        let weak = self.me.clone();
        let sheet = Adding::open(&self.root, self.client.clone(), self.toast.clone(), place, inside, move || {
            if let Some(this) = weak.upgrade() {
                (this.want)(Want::Again);
            }
        });
        (self.want)(Want::Sheet(sheet));
    }

    /// Does what was chosen for a member, and asks first before one is taken
    /// out.
    fn do_with(&self, member: &Member, act: Act) {
        let role = |role| AdminAction::Role { user: member.id.clone(), role, rights: None, tag: None, password: None };
        match act {
            Act::Message => self.write_to(member),
            Act::MakeAdmin => self.administer(member, role(MemberRole::Admin)),
            Act::NoAdmin => self.administer(member, role(MemberRole::Member)),
            Act::Remove => {
                let question = Question {
                    title: trf("Remove {} from the group?", &member.name),
                    body: String::new(),
                    tick: None,
                    accept: tr("Remove from the group"),
                };
                let (weak, member) = (self.me.clone(), member.clone());
                ask::ask(&self.root, question, move |_| {
                    if let Some(this) = weak.upgrade() {
                        let action = AdminAction::Remove { users: vec![member.id.clone()], delete_messages: false };
                        this.administer(&member, action);
                    }
                });
            }
        }
    }

    /// Has the service do something with a member. The row says so until it
    /// answers.
    fn administer(&self, member: &Member, action: AdminAction) {
        let place = self.state.borrow().place();
        self.members.set_busy(&member.id, true);
        let (client, weak, toast, member) = (self.client.clone(), self.me.clone(), self.toast.clone(), member.clone());
        glib::spawn_future_local(async move {
            let answer = administer(&client, &place, action).await;
            let refused = match &answer {
                Ok(result) => refusals(result, |_| Some(member.name.clone())),
                Err(e) => Some(explain(e, "Could not change the chat")),
            };
            if let Some(refused) = refused {
                toast(refused);
            }
            let Some(this) = weak.upgrade() else { return };
            this.members.set_busy(&member.id, false);
            if answer.is_ok() {
                (this.want)(Want::Again);
            }
        });
    }

    /// Opens the conversation with a member alone.
    fn write_to(&self, member: &Member) {
        let account = self.state.borrow().chat.account.clone();
        self.members.set_busy(&member.id, true);
        let (client, weak, toast, id) = (self.client.clone(), self.me.clone(), self.toast.clone(), member.id.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(Request::StartChat { account, contact: id.clone() }).await;
            if let Err(e) = &reply {
                toast(explain(e, "Could not open the chat"));
            }
            // Gone meanwhile: the user is somewhere else.
            let Some(this) = weak.upgrade() else { return };
            this.members.set_busy(&id, false);
            if let Ok(Reply::Chat { chat, .. }) = reply {
                (this.want)(Want::Open(Box::new(chat)));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::account;

    const FEATURES: [&str; 8] = [
        feature::DETAILS,
        feature::SEARCH,
        feature::MUTE,
        feature::STORAGE,
        feature::CAPS,
        feature::CHAT_ACTIONS,
        feature::CHATS,
        feature::CONTACTS,
    ];

    fn chat(kind: ChatKind, caps: &[&str]) -> Chat {
        Chat { account: "a".into(), id: "c".into(), kind, caps: Some(caps.iter().map(|c| c.to_string()).collect()), ..Chat::default() }
    }

    fn of(chat: &Chat, details: Option<&ChatDetails>, features: &[&str]) -> Vec<Section> {
        sections(&account("a", Protocol::Whatsapp), chat, details, |name| features.contains(&name))
    }

    fn group() -> ChatDetails {
        ChatDetails { topic: Some("Dinners".into()), member_count: Some(4), members: vec![Member::default()], ..ChatDetails::default() }
    }

    fn person() -> ChatDetails {
        ChatDetails { topic: Some("At work".into()), address: Some("+1 555 0100".into()), online: Some(true), ..ChatDetails::default() }
    }

    #[test]
    fn the_page_of_a_person_says_who_it_is() {
        use Section::*;
        let ana = chat(ChatKind::Direct, &[cap::CHAT_CLEAR]);
        assert_eq!(of(&ana, Some(&person()), &FEATURES), [Address, About, Presence, Media, Mute, Keep, Search, Danger]);
        // What nobody tells is not there.
        assert_eq!(of(&ana, None, &FEATURES), [Media, Mute, Keep, Search, Danger]);
        assert_eq!(of(&ana, Some(&ChatDetails::default()), &FEATURES), [Media, Mute, Keep, Search, Danger]);
        let empty = ChatDetails { topic: Some(" ".into()), address: Some(String::new()), last_seen: Some(1), ..ChatDetails::default() };
        assert_eq!(of(&ana, Some(&empty), &FEATURES), [Presence, Media, Mute, Keep, Search, Danger]);
        // Nobody runs a chat of two, whatever the caps say.
        let all = chat(ChatKind::Direct, &[cap::ADMIN_ADD, cap::ADMIN_DESCRIPTION]);
        assert_eq!(of(&all, Some(&ChatDetails::default()), &FEATURES), [Media, Mute, Keep, Search, Danger]);
    }

    #[test]
    fn the_page_of_a_group_says_who_is_in_it() {
        use Section::*;
        let club = chat(ChatKind::Group, &[cap::CHAT_LEAVE]);
        assert_eq!(of(&club, Some(&group()), &FEATURES), [Topic, Media, Mute, Keep, Search, Members, Danger]);
        // They come a moment later.
        assert_eq!(of(&club, None, &FEATURES), [Media, Mute, Keep, Search, Danger]);
        assert_eq!(of(&club, Some(&ChatDetails::default()), &FEATURES), [Media, Mute, Keep, Search, Danger]);
        let counted = ChatDetails { member_count: Some(5210), ..ChatDetails::default() };
        assert_eq!(of(&chat(ChatKind::Channel, &[]), Some(&counted), &FEATURES), [Media, Mute, Keep, Search, Members, Danger]);
        // What there is not yet can be written by those who may.
        let run = chat(ChatKind::Group, &[cap::ADMIN_DESCRIPTION, cap::ADMIN_ADD]);
        assert_eq!(of(&run, Some(&ChatDetails::default()), &FEATURES), [Topic, Media, Mute, Keep, Search, Members, Danger]);
        // But not from outside.
        let left = Chat { membership: Membership::Left, ..run };
        assert_eq!(of(&left, Some(&ChatDetails::default()), &FEATURES), [Media, Mute, Keep, Search, Danger]);
    }

    #[test]
    fn what_the_service_cannot_do_is_not_on_the_page() {
        use Section::*;
        let run = chat(ChatKind::Group, &[cap::ADMIN_DESCRIPTION, cap::ADMIN_ADD, cap::CHAT_LEAVE, cap::CHAT_CLEAR]);
        let without = |gone: &[&str]| -> Vec<&str> { FEATURES.into_iter().filter(|name| !gone.contains(name)).collect() };
        let bare = ChatDetails::default();
        assert_eq!(of(&run, Some(&bare), &without(&[feature::CAPS, feature::CHAT_ACTIONS])), [Media, Mute, Keep, Search]);
        assert_eq!(of(&run, Some(&group()), &without(&[feature::CHAT_ACTIONS])), [Topic, Media, Mute, Keep, Search, Members]);
        assert_eq!(of(&run, Some(&bare), &without(&[feature::SEARCH])), [Topic, Mute, Keep, Members, Danger]);
        assert_eq!(of(&run, None, &[feature::DETAILS]), []);
        assert_eq!(of(&run, None, &[feature::MUTE]), [Mute]);
        assert_eq!(of(&run, None, &[feature::STORAGE]), [Keep]);
    }

    #[test]
    fn only_accounts_with_details_have_the_page() {
        let mut able = account("a", Protocol::Whatsapp);
        assert!(!offered(&able, |_| true));
        able.features.details = true;
        assert!(offered(&able, |name| name == feature::DETAILS) && !offered(&able, |_| false));
    }

    #[test]
    fn only_a_number_is_called_one() {
        for number in ["+1 555 0100", "(555) 01-00", "5550100"] {
            assert!(is_number(number), "{number}");
        }
        for other in ["", "@ana", "@ana:example.org", "ana@example.org", "@1234", "+1"] {
            assert!(!is_number(other), "{other}");
        }
    }

    #[test]
    fn each_refusal_says_whose_it_is() {
        let result = |refused: &[(&str, &str)]| AdminResult {
            refused: refused.iter().map(|(id, why)| (id.to_string(), why.to_string())).collect(),
            ..AdminResult::default()
        };
        let name = |id: &str| (id == "ana").then(|| "Ana".to_string());
        assert_eq!(refusals(&result(&[]), name), None);
        assert_eq!(refusals(&result(&[("ana", "No"), ("x", "Not now")]), name).as_deref(), Some("Ana: No\nNot now"));
    }
}
