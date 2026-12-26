//! Where the page about the open chat is: beside the conversation on a very
//! wide window, a dialog over it on a desktop, and a page of its own on a phone.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use super::ChatView;
use crate::chat_menu::Choice;
use crate::details::{self, Details, Want};
use crate::explain::explain;
use crate::fit;
use crate::i18n::tr;
use crate::toasts::Toast;

/// Width of the page beside the conversation, and the size of the dialog.
pub const PANE: i32 = 360;
const DIALOG: (i32, i32) = (480, 680);

/// Something chosen for a chat, and where to say how that went.
pub type OnChoice = Rc<dyn Fn(&(String, String), Choice, Toast)>;
/// A conversation that was begun from here.
pub type OnChat = Rc<dyn Fn(Chat)>;

#[derive(Clone)]
enum Host {
    Pane,
    Dialog(adw::Dialog),
    Page(adw::NavigationPage),
}

/// The same, without what it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Pane,
    Dialog,
    Page,
}

impl Host {
    fn kind(&self) -> Kind {
        match self {
            Host::Pane => Kind::Pane,
            Host::Dialog(_) => Kind::Dialog,
            Host::Page(_) => Kind::Page,
        }
    }
}

/// The page while it is open.
pub struct Aside {
    page: Rc<Details>,
    host: Host,
}

/// Whether the user left a group that they were in a moment ago.
pub fn just_left(before: &Chat, now: &Chat) -> bool {
    before.id == now.id && before.membership == Membership::Member && now.membership == Membership::Left
}

impl ChatView {
    /// `choice` does something with the chat, as its row in the list does.
    pub fn on_choice(&self, choice: impl Fn(&(String, String), Choice, Toast) + 'static) {
        *self.on_choice.borrow_mut() = Some(Rc::new(choice));
    }

    /// `chat` opens a conversation that was begun.
    pub fn on_chat(&self, chat: impl Fn(Chat) + 'static) {
        *self.on_chat.borrow_mut() = Some(Rc::new(chat));
    }

    fn kind(&self) -> Kind {
        match (self.very_wide.get(), fit::is_wide()) {
            (true, _) => Kind::Pane,
            (_, true) => Kind::Dialog,
            _ => Kind::Page,
        }
    }

    /// Whether there is a page about the open chat.
    pub(super) fn has_details_page(&self) -> bool {
        let st = self.state.borrow();
        let account = st.chat.as_ref().and_then(|chat| st.accounts.iter().find(|account| account.id == chat.account));
        account.is_some_and(|account| details::offered(account, |feature| self.client.has(feature)))
    }

    /// The header was tapped. Beside the conversation that closes the page too.
    pub(super) fn turn_aside(&self) {
        let host = self.aside.borrow().as_ref().map(|aside| aside.host.kind());
        match host {
            None => {
                self.open_aside();
                self.ask_details();
            }
            Some(Kind::Pane) => {
                self.pane.set(false);
                self.leave_aside();
            }
            Some(_) => {}
        }
    }

    /// Puts the page about the open chat where there is room for it.
    pub(super) fn open_aside(&self) {
        if !self.has_details_page() {
            return;
        }
        let weak = self.me.clone();
        let page = Details::new(self.client.clone(), self.toast.clone(), move |want| {
            if let Some(this) = weak.upgrade() {
                this.aside_wants(want);
            }
        });
        let kind = self.kind();
        // It stays for the next conversations.
        self.pane.set(self.pane.get() || kind == Kind::Pane);
        self.put_aside(page, kind);
        self.show_aside();
    }

    fn put_aside(&self, page: Rc<Details>, kind: Kind) {
        page.set_closes(kind == Kind::Pane);
        let host = match kind {
            Kind::Pane => {
                self.side.set_child(Some(&page.root));
                self.panes.set_show_sidebar(true);
                Host::Pane
            }
            Kind::Dialog => {
                let dialog = adw::Dialog::new();
                dialog.set_title(tr("Details"));
                dialog.set_content_width(DIALOG.0);
                dialog.set_content_height(DIALOG.1);
                dialog.set_child(Some(&page.root));
                dialog.set_focus(Some(page.first()));
                let weak = self.me.clone();
                dialog.connect_closed(move |dialog| {
                    let Some(this) = weak.upgrade() else { return };
                    let ours = matches!(this.aside.borrow().as_ref(), Some(Aside { host: Host::Dialog(open), .. }) if open == dialog);
                    if ours {
                        this.aside.take();
                    }
                });
                dialog.present(Some(&self.page));
                Host::Dialog(dialog)
            }
            Kind::Page => {
                let shown = adw::NavigationPage::new(&page.root, tr("Details"));
                self.pages.push(&shown);
                page.first().grab_focus();
                Host::Page(shown)
            }
        };
        self.aside.replace(Some(Aside { page, host }));
    }

    /// Takes the page out of where it is, and gives it back.
    fn take_aside(&self) -> Option<Rc<Details>> {
        let Aside { page, host } = self.aside.take()?;
        match host {
            Host::Pane => self.side.set_child(gtk::Widget::NONE),
            Host::Dialog(dialog) => {
                dialog.set_child(gtk::Widget::NONE);
                dialog.force_close();
            }
            Host::Page(shown) => {
                // What was opened from it stays over the conversation.
                let above = self.pages.visible_page().filter(|above| *above != shown);
                let left: Vec<adw::NavigationPage> = std::iter::once(self.messages_page.clone()).chain(above).collect();
                self.pages.replace(&left);
                shown.set_child(gtk::Widget::NONE);
            }
        }
        Some(page)
    }

    /// Takes the page away, as the user does.
    pub(super) fn leave_aside(&self) {
        let host = self.aside.borrow().as_ref().map(|aside| aside.host.clone());
        match host {
            Some(Host::Pane) => {
                self.take_aside();
                self.panes.set_show_sidebar(false);
            }
            // Each tells when it is gone.
            Some(Host::Dialog(dialog)) => {
                dialog.close();
            }
            Some(Host::Page(_)) => {
                self.pages.pop_to_page(&self.messages_page);
            }
            None => {}
        }
    }

    /// Closes the sheet that was opened from the page. It stays while the page
    /// only goes from one place to another.
    pub(super) fn leave_sheet(&self) {
        if let Some(sheet) = self.sheet.upgrade() {
            sheet.close();
        }
    }

    pub(super) fn aside_popped(&self, page: &adw::NavigationPage) {
        let ours = matches!(self.aside.borrow().as_ref(), Some(Aside { host: Host::Page(open), .. }) if open == page);
        if ours {
            self.aside.take();
        }
    }

    /// The same, where it covers the conversation.
    pub(super) fn uncover(&self) {
        if self.aside.borrow().as_ref().is_some_and(|aside| aside.host.kind() != Kind::Pane) {
            self.leave_aside();
        }
    }

    /// Another chat is open, or none: what is beside it is about that one.
    pub(super) fn renew_aside(&self) {
        self.take_aside();
        let stays = self.pane.get() && self.kind() == Kind::Pane && self.has_details_page();
        if stays {
            self.open_aside();
        } else {
            self.panes.set_show_sidebar(false);
        }
    }

    /// The window has room for the page beside the conversation, or no more.
    pub fn set_very_wide(&self, very_wide: bool) {
        self.very_wide.set(very_wide);
        self.place_aside();
    }

    /// Puts the page where it goes on a window of this width.
    pub(super) fn place_aside(&self) {
        let (now, goes) = (self.aside.borrow().as_ref().map(|aside| aside.host.kind()), self.kind());
        match now {
            Some(now) if now == goes => {}
            // Nothing covers the conversation by itself. With the room it is
            // there again.
            Some(Kind::Pane) => self.leave_aside(),
            Some(_) => {
                let media = self.shared.borrow().is_some();
                let page = self.take_aside();
                if let Some(page) = page.filter(|_| !media || goes == Kind::Pane) {
                    self.pane.set(self.pane.get() || goes == Kind::Pane);
                    self.put_aside(page, goes);
                }
            }
            None if self.pane.get() && goes == Kind::Pane => {
                self.open_aside();
                self.ask_details();
            }
            None => {}
        }
    }

    /// Shows on the page how the chat is by now.
    pub(super) fn show_aside(&self) {
        let Some(page) = self.aside.borrow().as_ref().map(|aside| aside.page.clone()) else { return };
        let (chat, accounts, details) = {
            let st = self.state.borrow();
            let Some(chat) = st.chat.clone() else { return };
            (chat, st.accounts.clone(), st.details.clone())
        };
        page.show(&chat, &accounts, details.as_ref());
    }

    fn aside_wants(&self, want: Want) {
        let Some((kind, toast)) = self.aside.borrow().as_ref().map(|aside| (aside.host.kind(), aside.page.toast.clone())) else { return };
        match want {
            // On a phone it goes over the page, and back to it.
            Want::Media if kind == Kind::Page => self.push_shared(),
            Want::Media => self.open_shared(),
            Want::Search => {
                self.show_messages();
                self.start_search();
            }
            Want::Do(choice) => {
                let does = self.on_choice.borrow().clone();
                if let (Some(does), Some(key)) = (does, self.key()) {
                    does(&key, choice, toast);
                }
            }
            Want::Again => self.ask_details(),
            Want::Sheet(sheet) => self.sheet.set(Some(&sheet)),
            Want::Open(chat) => {
                self.uncover();
                let opens = self.on_chat.borrow().clone();
                if let Some(opens) = opens {
                    opens(*chat);
                }
            }
            Want::Close => {
                self.pane.set(false);
                self.leave_aside();
            }
        }
    }

    /// Asks who is there: when the chat is opened, when its page is, and after
    /// something of it changed.
    pub(super) fn ask_details(&self) {
        if !self.has_details_page() {
            return;
        }
        let Some(key) = self.key() else { return };
        let turn = self.asked_details.get() + 1;
        self.asked_details.set(turn);
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let request = Request::ChatDetails { account: key.0.clone(), chat: key.1.clone() };
            let reply = client.request(request).await;
            // The last one asked for says how it is now.
            let there = |this: &Rc<ChatView>| this.asked_details.get() == turn && this.is_still_current(&key);
            let Some(this) = weak.upgrade().filter(there) else { return };
            match reply {
                Ok(Reply::ChatDetails { details }) => {
                    this.members_are(details);
                    this.show_status();
                    this.show_aside();
                }
                Ok(_) => {}
                Err(e) => {
                    log::info!("[ui] asking who is in the chat: {e:#}");
                    let known = this.state.borrow().details.is_some();
                    let toast = this.aside.borrow().as_ref().map(|aside| aside.page.toast.clone());
                    // The page is short of what it is for.
                    if let Some(toast) = toast.filter(|_| !known) {
                        toast(explain(&e, "Could not load the list"));
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_left_once() {
        let of = |membership| Chat { id: "c".into(), membership, ..Chat::default() };
        assert!(just_left(&of(Membership::Member), &of(Membership::Left)));
        assert!(!just_left(&of(Membership::Left), &of(Membership::Left)));
        assert!(!just_left(&of(Membership::Member), &of(Membership::Member)));
        assert!(!just_left(&of(Membership::Left), &of(Membership::Member)));
        // Another one that was left long ago.
        assert!(!just_left(&Chat { id: "b".into(), ..Chat::default() }, &of(Membership::Left)));
    }
}
