//! Bringing people into a group: a sheet with the contacts who are not in it
//! yet, and after that those who do not let others add them and can only be
//! invited.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::model::*;

use super::{Place, administer, refusals};
use crate::client::Client;
use crate::contacts::{Chips, People, over_list};
use crate::explain::explain;
use crate::i18n::{tr, trf};
use crate::toasts::{self, Toast};
use crate::{fit, motion};

pub struct Adding {
    dialog: adw::Dialog,
    pages: adw::NavigationView,
    client: Client,
    toast: Toast,
    /// Shows a text once the sheet is gone.
    beneath: Toast,
    /// The group.
    place: Place,
    people: Rc<People>,
    chips: Chips,
    add: gtk::Button,
    /// Told when the service did something.
    added: Rc<dyn Fn()>,
    busy: Cell<bool>,
    me: Weak<Adding>,
}

impl Adding {
    /// Opens the sheet over `parent`, and gives it. `inside` are those who are
    /// in the group already, and `added` is told when the service did
    /// something.
    pub fn open(
        parent: &impl IsA<gtk::Widget>,
        client: Client,
        beneath: Toast,
        place: Place,
        inside: HashSet<String>,
        added: impl Fn() + 'static,
    ) -> adw::Dialog {
        let dialog = adw::Dialog::new();
        dialog.set_title(tr("Add members"));
        dialog.set_content_width(420);
        dialog.set_content_height(600);
        dialog.add_css_class("new-chat");
        let overlay = adw::ToastOverlay::new();
        let toast = toasts::on(&overlay, toasts::USUAL);
        let people = People::new(client.clone(), true);
        people.leave_out(inside);
        let (above, scroll) = over_list(&people.search, &people.list);
        let chips = Chips::new();
        let add = gtk::Button::with_label(tr("Add members"));
        add.add_css_class("suggested-action");
        add.set_hexpand(true);
        let below = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        below.add_css_class("group-end");
        below.append(&add);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.add_top_bar(&chips.root);
        view.add_top_bar(&above);
        view.set_content(Some(&scroll));
        view.add_bottom_bar(&below);
        view.set_bottom_bar_style(adw::ToolbarStyle::Raised);
        let pages = adw::NavigationView::new();
        pages.add(&adw::NavigationPage::new(&view, tr("Add members")));
        overlay.set_child(Some(&pages));
        dialog.set_child(Some(&overlay));

        let account = place.0.clone();
        let this = Rc::new_cyclic(|me| Adding {
            dialog,
            pages,
            client,
            toast,
            beneath,
            place,
            people,
            chips,
            add,
            added: Rc::new(added),
            busy: Cell::new(false),
            me: me.clone(),
        });
        let weak = this.me.clone();
        this.people.on_picked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.refresh();
            }
        });
        let weak = this.me.clone();
        this.add.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.go();
            }
        });
        let of = this.dialog.downgrade();
        this.people.search.connect_stop_search(move |_| {
            if let Some(dialog) = of.upgrade() {
                dialog.close();
            }
        });
        // It is there for as long as the sheet is.
        let held = RefCell::new(Some(this.clone()));
        this.dialog.connect_closed(move |_| {
            held.take();
        });
        this.people.show(&account);
        this.refresh();
        // On a phone the field would bring up the keyboard, over the list.
        let first: &gtk::Widget = if fit::is_wide() { this.people.search.upcast_ref() } else { this.people.list.upcast_ref() };
        this.dialog.set_focus(Some(first));
        this.dialog.present(Some(parent));
        this.dialog.clone()
    }

    fn refresh(&self) {
        self.chips.show(&self.people);
        self.add.set_sensitive(!self.busy.get() && !self.people.chosen().is_empty());
    }

    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        if busy {
            self.add.set_child(Some(&motion::busy_with(16, tr("Add members"), gtk::Orientation::Horizontal)));
        } else {
            self.add.set_label(tr("Add members"));
        }
        self.refresh();
    }

    fn go(&self) {
        let chosen = self.people.chosen();
        if self.busy.get() || chosen.is_empty() {
            return;
        }
        self.set_busy(true);
        let action = AdminAction::Add { users: chosen.iter().map(|contact| contact.id.clone()).collect(), history: false };
        let (client, place, weak, beneath) = (self.client.clone(), self.place.clone(), self.me.clone(), self.beneath.clone());
        let added = self.added.clone();
        glib::spawn_future_local(async move {
            let answer = administer(&client, &place, action).await;
            let this = weak.upgrade().inspect(|this| this.set_busy(false));
            match answer {
                Ok(result) => {
                    added();
                    let refused = refusals(&result, |id| chosen.iter().find(|contact| contact.id == id).map(|contact| contact.name.clone()));
                    let nobody = result.invite.is_empty() && !result.refused.is_empty() && result.refused.len() >= chosen.len();
                    // It goes once all is done, and without anybody in it stays
                    // to choose others.
                    let shown = this.filter(|this| {
                        if result.invite.is_empty() && !nobody {
                            this.dialog.close();
                        }
                        !result.invite.is_empty() || nobody
                    });
                    if let Some(refused) = refused {
                        (shown.as_ref().map_or(&beneath, |this| &this.toast))(refused);
                    }
                    match shown {
                        Some(this) if !result.invite.is_empty() => this.show_invited(&result.invite),
                        // Closed before the answer came.
                        None => result.invite.iter().for_each(|contact| beneath(trf("{} can only be invited", &contact.name))),
                        _ => {}
                    }
                }
                Err(e) => (this.as_ref().map_or(&beneath, |this| &this.toast))(explain(&e, "Could not add the person")),
            }
        });
    }

    /// Shows those who can only be invited, in the place of the contacts.
    fn show_invited(&self, contacts: &[Contact]) {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        list.set_valign(gtk::Align::Start);
        for contact in contacts {
            list.append(&self.invitation(contact));
        }
        for margin in [gtk::Widget::set_margin_top, gtk::Widget::set_margin_bottom, gtk::Widget::set_margin_start, gtk::Widget::set_margin_end] {
            margin(list.upcast_ref(), 12);
        }
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_child(Some(&list));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&scroll));
        // There is no way back: the others are in the group now.
        self.pages.replace(&[adw::NavigationPage::new(&view, tr("Add members"))]);
        // The button that had the focus is gone.
        list.child_focus(gtk::DirectionType::TabForward);
    }

    fn invitation(&self, contact: &Contact) -> gtk::ListBoxRow {
        let face = adw::Avatar::new(40, Some(&contact.name), true);
        if let Some(picture) = contact.avatar.as_deref().and_then(|path| gdk::Texture::from_filename(path).ok()) {
            face.set_custom_image(Some(&picture));
        }
        face.set_valign(gtk::Align::Start);
        let said = gtk::Label::new(Some(&trf("{} can only be invited", &contact.name)));
        said.set_wrap(true);
        said.set_wrap_mode(pango::WrapMode::WordChar);
        said.set_xalign(0.0);
        let send = gtk::Button::with_label(tr("Send invitation"));
        // What it turns into once that is done.
        let sent = gtk::Image::from_icon_name("object-select-symbolic");
        sent.set_pixel_size(20);
        sent.set_tooltip_text(Some(tr("Sent")));
        sent.set_halign(gtk::Align::Start);
        sent.add_css_class("success");
        let answer = gtk::Stack::new();
        answer.set_halign(gtk::Align::Start);
        answer.set_hhomogeneous(false);
        answer.add_named(&send, Some("send"));
        answer.add_named(&sent, Some("sent"));
        let text = gtk::Box::new(gtk::Orientation::Vertical, 6);
        text.set_hexpand(true);
        text.append(&said);
        text.append(&answer);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.add_css_class("fact");
        content.append(&face);
        content.append(&text);
        let row = gtk::ListBoxRow::new();
        row.set_activatable(false);
        row.set_child(Some(&content));

        let (client, place, toast, contact) = (self.client.clone(), self.place.clone(), self.toast.clone(), contact.clone());
        let (answer, added, beneath) = (answer.downgrade(), self.added.clone(), self.beneath.clone());
        let busy = Rc::new(Cell::new(false));
        send.connect_clicked(move |send| {
            // One at a time, and the button keeps the focus.
            if busy.replace(true) {
                return;
            }
            send.set_child(Some(&motion::busy_with(16, tr("Send invitation"), gtk::Orientation::Horizontal)));
            let action = AdminAction::Invite { users: vec![contact.id.clone()] };
            let (client, place, toast, name) = (client.clone(), place.clone(), toast.clone(), contact.name.clone());
            let (send, answer, busy) = (send.downgrade(), answer.clone(), busy.clone());
            let (added, beneath) = (added.clone(), beneath.clone());
            glib::spawn_future_local(async move {
                let refused = match administer(&client, &place, action).await {
                    Ok(result) => refusals(&result, |_| Some(name.clone())),
                    Err(e) => Some(explain(&e, "Could not send the invitation")),
                };
                if refused.is_none() {
                    added();
                }
                let (Some(send), Some(answer)) = (send.upgrade(), answer.upgrade()) else {
                    // Closed before the answer came.
                    refused.into_iter().for_each(|refused| beneath(refused));
                    return;
                };
                busy.set(false);
                match refused {
                    Some(refused) => {
                        send.set_label(tr("Send invitation"));
                        toast(refused);
                    }
                    None => {
                        answer.set_visible_child_name("sent");
                        // Its button is gone, and the keys go on from the row.
                        if let Some(row) = answer.ancestor(gtk::ListBoxRow::static_type()) {
                            row.grab_focus();
                        }
                    }
                }
            });
        });
        row
    }
}
