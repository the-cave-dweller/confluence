//! What is done with the messages of the conversation: their menu, changing
//! and deleting them, sending them again, and going to one.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{glib, graphene};
use confluence_core::ipc::{Request, feature};
use confluence_core::model::*;

use super::rows::{self, Hunt, Step};
use super::{ChatView, Editing, is_at_end, unsent_first};
use crate::explain::explain;
use crate::i18n::tr;
use crate::message_menu::{self, Choice, Entry, Gates};
use crate::shared_media::SharedMedia;
use crate::transfers::{self, Key};
use crate::{album, bubbles, motion, network, one_file};

/// How often a message to go to is looked at again until it has its place,
/// and how many times.
const PLACE_AGAIN: (Duration, u32) = (Duration::from_millis(60), 20);
/// How long the message that was gone to stays marked.
const MARKED: Duration = Duration::from_millis(1000);

impl ChatView {
    /// `choose` lets the user pick where to forward a message.
    pub fn on_forward(&self, choose: impl Fn(Key) + 'static) {
        *self.on_forward.borrow_mut() = Some(Rc::new(choose));
    }

    /// The message with this id, or the one that took its place, and the row
    /// and the bubble that show it. In an album those are its first one's.
    pub(super) fn now(&self, id: &str) -> Option<(Message, gtk::Box, gtk::Widget)> {
        let st = self.state.borrow();
        let at = st.items.iter().position(|i| i.msg.id == id || i.msg.replaces.as_deref() == Some(id))?;
        let shows = &st.items[album::first_of(&st.messages(), at)];
        Some((st.items[at].msg.clone(), shows.row.clone().upcast(), shows.bubble.as_ref()?.widget.clone()))
    }

    pub(super) fn gates(&self, m: &Message) -> Gates {
        let path = match &m.content {
            Content::Media(media) => media.path.as_deref(),
            _ => None,
        };
        Gates {
            resend: self.client.has(feature::RESEND),
            edit: self.client.has(feature::EDIT),
            forward: self.client.has(feature::FORWARD) && self.on_forward.borrow().is_some(),
            storage: self.client.has(feature::STORAGE),
            edits: self.features(&m.account).edit,
            file: bubbles::has_file(m),
            ours: path.is_some_and(one_file::is_ours),
            keeps: !network::for_stickers(&self.state.borrow().accounts).is_empty(),
            writes: self.answers(),
            reacts: !self.is_text_only(),
        }
    }

    /// Shows what can be done with a message, at a point of its bubble.
    pub(super) fn show_menu(&self, id: &str, at: (f64, f64)) {
        let Some((m, row, bubble)) = self.now(id) else { return };
        let point = bubble.compute_point(&row, &graphene::Point::new(at.0 as f32, at.1 as f32));
        let at = point.map_or(at, |point| (point.x() as f64, point.y() as f64));
        let accounts = self.state.borrow().accounts.clone();
        let (weak, id) = (self.me.clone(), id.to_string());
        message_menu::show(&row, at, &m, &self.gates(&m), &accounts, move |choice| {
            if let Some(this) = weak.upgrade() {
                this.choose(&id, at, choice);
            }
        });
    }

    pub(super) fn choose(&self, id: &str, at: (f64, f64), choice: Choice) {
        // As it is by now: it may have been sent or changed meanwhile.
        let Some((m, row, _)) = self.now(id) else { return };
        let entry = match choice {
            Choice::Do(entry) => entry,
            Choice::React(emoji) => return self.react(&m, &emoji),
            Choice::MoreReactions => {
                let (weak, id) = (self.me.clone(), m.id);
                return message_menu::pick_emoji(&row, at, move |emoji| {
                    if let Some(this) = weak.upgrade()
                        && let Some((m, ..)) = this.now(&id)
                    {
                        this.react(&m, &emoji);
                    }
                });
            }
            Choice::KeepIn(network) => return self.keep(&m, network),
        };
        match entry {
            Entry::Retry => self.resend(&m.id, false),
            Entry::AsAudio => self.resend(&m.id, true),
            Entry::Reply => self.set_reply(Some(m)),
            Entry::Copy => {
                if let Some(text) = message_menu::text_of(&m) {
                    self.page.clipboard().set_text(text);
                }
            }
            Entry::Forward => {
                let choose = self.on_forward.borrow().clone();
                if let Some(choose) = choose {
                    choose(transfers::key_of(&m));
                }
            }
            Entry::Edit => {
                if let Content::Text { body } = &m.content {
                    let body = body.clone();
                    self.start_edit(m, &body);
                }
            }
            Entry::SaveCopy => one_file::save_copy(&m, &self.page, &self.toast),
            Entry::OpenWith => one_file::open_with(&m, &self.page, &self.toast),
            Entry::DropFile => {
                let (client, toast, weak) = (self.client.clone(), self.toast.clone(), self.me.clone());
                glib::spawn_future_local(async move {
                    if one_file::drop_file(&client, transfers::key_of(&m), &toast).await
                        && let Some(this) = weak.upgrade()
                    {
                        this.media_removed();
                    }
                });
            }
            // It comes with the network to keep it in.
            Entry::Keep => {}
            Entry::Details => message_menu::show_details(&m, &self.page),
            Entry::Delete => self.delete(&m),
        }
    }

    /// Asks the service for something that shows by itself once it is done.
    pub(super) fn ask(&self, request: Request, action: &'static str) {
        self.client.ask(request, action, &self.toast, Some(&self.repeatable));
    }

    /// Gives a reaction, or takes it back when it is given already.
    fn react(&self, m: &Message, emoji: &str) {
        let given = m.reactions.iter().any(|r| r.mine && r.emoji == emoji);
        let (account, chat, message) = transfers::key_of(m);
        let emoji = if given { String::new() } else { emoji.to_string() };
        self.ask(Request::React { account, chat, message, emoji }, "Could not react");
    }

    /// The same for a message that is known by its id.
    pub(super) fn react_to(&self, id: &str, emoji: &str) {
        if let Some((m, ..)) = self.now(id) {
            self.react(&m, emoji);
        }
    }

    /// Keeps a message as a sticker.
    fn keep(&self, m: &Message, network: Protocol) {
        let (account, chat, message) = transfers::key_of(m);
        let request = Request::SaveSticker { account, chat, message, network: Some(network) };
        let (client, toast) = (self.client.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            match client.request(request).await {
                Ok(_) => toast(tr("Sticker saved").to_string()),
                Err(e) => {
                    log::warn!("[ui] keeping a sticker: {e:#}");
                    toast(tr("Could not save the sticker").to_string());
                }
            }
        });
    }

    /// Sends again a message that did not leave.
    pub(super) fn resend(&self, id: &str, as_file: bool) {
        let Some((m, ..)) = self.now(id) else { return };
        let (account, chat, message) = transfers::key_of(&m);
        self.ask(Request::Resend { account, chat, message, as_file }, "Could not send the message");
    }

    fn delete(&self, m: &Message) {
        const DELETE: &str = "Could not delete the message";
        let (account, chat, message) = transfers::key_of(m);
        let request = move |for_everyone| Request::DeleteMessage {
            account: account.clone(),
            chat: chat.clone(),
            message: message.clone(),
            for_everyone,
        };
        if message_menu::deletes_at_once(m) {
            return self.ask(request(false), DELETE);
        }
        let for_everyone = m.outgoing && m.status != Delivery::Failed && self.features(&m.account).delete;
        let weak = self.me.clone();
        message_menu::ask_delete(m, for_everyone, &self.page, move |for_everyone| {
            if let Some(this) = weak.upgrade() {
                this.ask(request(for_everyone), DELETE);
            }
        });
    }

    /// Has the user change the text of a message, from `text` on.
    pub(super) fn start_edit(&self, m: Message, text: &str) {
        self.show_edit(m, text);
        self.go_to_entry();
    }

    /// Has the entry change the text of a message, without going there.
    pub(super) fn show_edit(&self, m: Message, text: &str) {
        self.set_reply(None);
        let written = self.text();
        {
            let mut st = self.state.borrow_mut();
            // From one message to another, what comes back is still what was
            // being written before the first.
            let before = st.editing.take().map_or(written, |editing| editing.before);
            st.editing = Some(Editing { message: m.clone(), before });
        }
        self.fill_entry(text);
        self.dress_action();
        self.show_bar(tr("Editing"), &m);
        let buffer = self.entry.buffer();
        buffer.place_cursor(&buffer.end_iter());
    }

    /// Leaves the message as it is, and brings back what was being written
    /// before. Returns the message that was being changed.
    pub(super) fn stop_edit(&self) -> Option<Message> {
        let editing = self.state.borrow_mut().editing.take()?;
        self.reply_bar.hide();
        self.fill_entry(&editing.before);
        self.dress_action();
        Some(editing.message)
    }

    /// A message that is gone cannot be changed. What the user made of it
    /// stays in the entry.
    pub(super) fn leave_edit_of(&self, id: &str) {
        if self.state.borrow().editing.as_ref().is_none_or(|editing| editing.message.id != id) {
            return;
        }
        let written = self.text();
        let Some(m) = self.stop_edit() else { return };
        if !is_same_text(&m, &written) {
            let before = self.text();
            self.fill_entry(&unsent_first(&written, &before));
        }
    }

    /// Changes the message for what is in the entry.
    pub(super) fn send_edit(&self) {
        let body = self.text().trim().to_string();
        if body.is_empty() {
            return;
        }
        let Some(m) = self.stop_edit() else { return };
        if is_same_text(&m, &body) {
            return;
        }
        let (account, chat, message) = transfers::key_of(&m);
        let request = Request::EditMessage { account, chat, message, body: body.clone(), entities: None };
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let Err(e) = client.request(request).await else { return };
            let Some(this) = weak.upgrade() else { return };
            (this.toast)(explain(&e, "Could not change the message"));
            // The new text exists nowhere else: the user can try once more,
            // or has it with what is written by now.
            let free = {
                let st = this.state.borrow();
                st.editing.is_none() && st.reply_to.is_none()
            };
            // It may have been deleted meanwhile.
            let there = this.now(&m.id).is_some_and(|(now, ..)| is_text(&now));
            let key = (m.account.clone(), m.chat.clone());
            if free && this.is_still_current(&key) && there {
                let chat = this.state.borrow().called_now(&key).1;
                this.start_edit(Message { chat, ..m }, &body);
            } else {
                this.put_back(&key, &body);
            }
        });
    }

    pub(super) fn is_searching(&self) -> bool {
        self.body.visible_child_name().as_deref() == Some("search")
    }

    pub(super) fn start_search(&self) {
        let Some(key) = self.key() else { return };
        // The recorder is out of sight then.
        self.finish_recording();
        self.sticker_toggle.set_active(false);
        self.body.set_visible_child_name("search");
        self.view.set_reveal_bottom_bars(false);
        self.dress_buttons();
        self.search.start(key);
    }

    pub(super) fn stop_search(&self) {
        if !self.is_searching() {
            return;
        }
        self.search.stop();
        self.body.set_visible_child_name("messages");
        self.view.set_reveal_bottom_bars(true);
        self.dress_buttons();
    }

    /// Shows the media of the conversation in the place of its messages.
    pub(super) fn open_shared(&self) {
        self.show_messages();
        self.push_shared();
    }

    /// The same, over what is there.
    pub(super) fn push_shared(&self) {
        let Some(chat) = self.state.borrow().chat.clone() else { return };
        self.finish_recording();
        let weak = self.me.clone();
        let leave = move || {
            if let Some(this) = weak.upgrade() {
                this.pages.pop();
            }
        };
        let (viewer, toast) = (self.viewer.clone(), self.toast.clone());
        let media = SharedMedia::new(&self.context(), viewer, toast, (chat.account, chat.id), &chat.name, leave);
        // What it was opened from had the focus and is out of sight, and Escape
        // goes back only from inside of the page.
        media.page.connect_shown(|page| {
            if page.focus_child().is_none() {
                page.child_focus(gtk::DirectionType::TabForward);
            }
        });
        self.pages.push(&media.page);
        *self.shared.borrow_mut() = Some(media);
    }

    /// Goes back to the messages from a search, from the media or from the page
    /// about the chat. One that is beside them stays there.
    pub fn show_messages(&self) {
        self.stop_search();
        self.leave_sheet();
        self.uncover();
        self.pages.pop_to_page(&self.messages_page);
    }

    /// Something that covered the messages is gone.
    pub(super) fn popped(&self, page: &adw::NavigationPage) {
        let media = self.shared.borrow().as_ref().is_some_and(|shared| shared.page == *page);
        if media {
            self.shared.take();
        }
        self.aside_popped(page);
    }

    /// Whether something can be written in the chat: not in a group that was
    /// left.
    pub(super) fn writes(&self) -> bool {
        self.state.borrow().chat.as_ref().is_none_or(|chat| chat.membership != Membership::Left)
    }

    /// Whether only text goes to the chat, as with the one in ARTON.
    pub(super) fn is_text_only(&self) -> bool {
        self.state.borrow().chat.as_ref().is_some_and(|chat| chat.takes_text_only())
    }

    /// Whether its messages can be answered.
    pub(super) fn answers(&self) -> bool {
        self.writes() && !self.is_text_only()
    }

    /// Goes to a message of the chat on screen and marks it for a moment.
    /// One that is not loaded is looked for in older pages.
    pub fn scroll_to(&self, message: &str) {
        self.show_messages();
        self.state.borrow_mut().target = Some(Hunt::new(message));
        self.look_for_target();
    }

    pub(super) fn look_for_target(&self) {
        let (step, id, row) = {
            let mut st = self.state.borrow_mut();
            // Whoever is loading looks again when that is done.
            if st.loading {
                drop(st);
                return self.say();
            }
            let Some(mut hunt) = st.target.take() else { return };
            let id = hunt.id.clone();
            let at = st.items.iter().position(|i| i.msg.id == id);
            let row = at.map(|at| st.items[album::first_of(&st.messages(), at)].row.clone().upcast());
            let step = hunt.step(row.is_some(), rows::next_page(st.store_more, st.net_more));
            if matches!(step, Step::Ask(_)) {
                st.target = Some(hunt);
            }
            (step, id, row)
        };
        self.say();
        match (step, row) {
            (Step::Show, Some(row)) => self.show_row(row, id, PLACE_AGAIN.1),
            (Step::Ask(from), _) => {
                log::debug!("[ui] looking for a message in the {from:?}");
                self.load_older(true);
            }
            _ => {
                log::debug!("[ui] the message is too far back");
                (self.toast)(tr("That message is too far back to show here").to_string());
            }
        }
    }

    /// How much of the bar under the messages is still on its way: it slides
    /// in when a search is left, and takes that room from them.
    fn bar_to_come(&self) -> f64 {
        let whole = self.bottom.parent().map_or(0, |bar| bar.height());
        (whole - self.view.bottom_bar_height()).max(0) as f64
    }

    /// Brings a row to the middle of the view once it has a place.
    fn show_row(&self, row: gtk::Box, id: String, tries: u32) {
        self.glide.stop();
        self.stick.set(false);
        let weak = self.me.clone();
        glib::timeout_add_local_once(PLACE_AGAIN.0, move || {
            let Some(this) = weak.upgrade() else { return };
            let adjustment = this.scroller.vadjustment();
            let place = this.place_in(&row).filter(|_| row.is_mapped());
            // The list may still be about to move for what came above.
            let settled = this.prepend_from.get().is_none() && this.moving.get() == 0;
            if tries > 0 && (place.is_none() || !settled) {
                return this.show_row(row, id, tries - 1);
            }
            let Some(place) = place else { return };
            let middle = (place.y() + place.height() / 2.0) as f64;
            adjustment.set_value(middle - (adjustment.page_size() - this.bar_to_come()) / 2.0);
            // Nobody tells when that is where it was already.
            this.stick.set(is_at_end(&adjustment));
            log::debug!("[ui] went to a message");
            if let Some((_, _, bubble)) = this.now(&id) {
                motion::flash(&bubble);
            }
            row.add_css_class("found");
            let marked = row.downgrade();
            glib::timeout_add_local_once(MARKED, move || {
                if let Some(row) = marked.upgrade() {
                    row.remove_css_class("found");
                }
            });
        });
    }
}

/// Whether there is a text in it to change.
pub(super) fn is_text(m: &Message) -> bool {
    matches!(m.content, Content::Text { .. })
}

fn is_same_text(m: &Message, text: &str) -> bool {
    matches!(&m.content, Content::Text { body } if body.trim() == text.trim())
}
