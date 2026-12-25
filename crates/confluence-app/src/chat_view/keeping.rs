//! What is being written in a chat: it is kept when the chat is left, and
//! taken up again when it opens, as far as it is still about something.

use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use super::drafts::{self, Draft, Key};
use super::{ChatView, PAGE, acts, is_same};

impl ChatView {
    /// `told` hears of a chat in which something else waits to be sent, when
    /// that did not come from the user.
    pub fn on_draft(&self, told: impl Fn(&Key) + 'static) {
        *self.on_draft.borrow_mut() = Some(std::rc::Rc::new(told));
    }

    pub(super) fn tell_draft(&self, key: &Key) {
        let told = self.on_draft.borrow().clone();
        if let Some(told) = told {
            told(key);
        }
    }

    /// What is in the entry now.
    fn draft_now(&self) -> Draft {
        let written = self.text();
        let st = self.state.borrow();
        let (text, reply, edit) = match &st.editing {
            Some(editing) => (editing.before.clone(), None, Some((editing.message.clone(), written))),
            None => (written, st.reply_to.clone(), None),
        };
        Draft { text, reply, edit, recording: st.unsent.clone() }
    }

    /// What waits to be sent in a chat, in one line.
    pub fn draft_line(&self, key: &Key) -> Option<String> {
        if self.key().as_ref() == Some(key) {
            return self.draft_now().line();
        }
        self.state.borrow().drafts.get(key).and_then(Draft::line)
    }

    /// The chat on screen is left: what is in the entry stays with it, and so
    /// does a recording that waits.
    pub(super) fn keep_draft(&self) {
        let left = self.draft_now();
        {
            let mut st = self.state.borrow_mut();
            (st.editing, st.reply_to, st.unsent) = (None, None, None);
            if let Some(key) = st.chat.as_ref().map(|c| (c.account.clone(), c.id.clone())) {
                st.drafts.put(key, left);
            }
        }
        self.reply_bar.set_visible(false);
        self.composer.set_visible_child_name("text");
    }

    /// Takes up what was being answered or changed, or was recorded. The focus
    /// stays where it is: on a phone it would bring up the keyboard.
    pub(super) fn go_on_with(&self, left: Draft) {
        if let Some(recording) = left.recording {
            self.offer_recording(recording);
        }
        if let Some((message, text)) = left.edit {
            self.show_edit(message, &text);
        } else if let Some(reply) = left.reply {
            let free = {
                let st = self.state.borrow();
                st.editing.is_none() && st.reply_to.is_none()
            };
            if free {
                self.show_reply(&reply);
                self.state.borrow_mut().reply_to = Some(reply);
            }
        }
    }

    /// Puts a recording in the recorder row of the chat on screen. Its file
    /// goes when another one is there. Returns whether it waits there now.
    fn offer_recording(&self, recording: OutgoingMedia) -> bool {
        let free = {
            let st = self.state.borrow();
            st.recorder.is_none() && st.unsent.is_none()
        };
        // The files that are kept here can be cleared at any time.
        let offered = free && drafts::is_there(&recording);
        if offered {
            self.hold_recording(recording);
        } else {
            drafts::throw_away(&recording);
        }
        offered
    }

    /// A recording did not leave: it waits again in the chat it was made for,
    /// if nothing else does. Returns whether it does.
    pub(super) fn keep_recording(&self, key: &Key, recording: OutgoingMedia) -> bool {
        if self.is_still_current(key) {
            return self.offer_recording(recording);
        }
        let (key, kept) = {
            let mut st = self.state.borrow_mut();
            let key = st.called_now(key);
            let kept = st.drafts.put_recording(key.clone(), recording);
            (key, kept)
        };
        self.note_draft();
        self.tell_draft(&key);
        kept
    }

    /// Something in the entry changed: it goes in the file once that rests.
    pub(super) fn note_draft(&self) {
        if self.changed.replace(Some(Instant::now())).is_none() {
            self.write_after(drafts::QUIET);
        }
    }

    fn write_after(&self, wait: Duration) {
        let weak = self.me.clone();
        glib::timeout_add_local_once(wait, move || {
            let Some(this) = weak.upgrade() else { return };
            // None when it was written meanwhile.
            let Some(last) = this.changed.get() else { return };
            match drafts::rest(last, Instant::now()) {
                Some(wait) => this.write_after(wait),
                None => this.write_drafts(),
            }
        });
    }

    /// Puts what waits in every chat in the file.
    pub fn write_drafts(&self) {
        self.changed.set(None);
        let open = self.key().map(|key| (key, self.draft_now()));
        self.state.borrow_mut().drafts.write(open);
    }

    /// The conversation goes out of sight, and is still the one that is open.
    pub fn leave(&self) {
        self.write_drafts();
        self.drop_mark();
    }

    /// It is in sight again, and so many messages came meanwhile.
    pub fn come_back(&self, unread: u32) {
        if unread == 0 {
            return;
        }
        self.drop_mark();
        self.state.borrow_mut().unread = unread;
        // The first page marks them when it comes.
        let here = !self.state.borrow().opening;
        if here && self.mark_new() {
            self.go_to_new();
        }
    }

    /// A chat is gone for good, with what waited in it.
    pub fn forget_draft(&self, key: &Key) {
        self.state.borrow_mut().drafts.discard(key);
        self.note_draft();
    }

    /// The messages of a chat are gone, and it may be there again at once.
    pub fn emptied(&self, key: &Key) {
        self.state.borrow_mut().drafts.emptied(key);
        self.note_draft();
    }

    /// Drops what waits in chats that are not there any more.
    pub fn keep_drafts(&self, there: impl Fn(&Key) -> bool) {
        self.state.borrow_mut().drafts.keep_only(there);
        self.note_draft();
    }

    /// The message that is answered or changed is this one now.
    fn about_is(&self, id: &str, now: &Message) {
        if matches!(now.content, Content::Deleted) {
            return self.leave_about(id);
        }
        if !acts::is_text(now) {
            self.leave_edit_of(id);
        }
        let answered = {
            let mut st = self.state.borrow_mut();
            st.reply_to.as_mut().filter(|m| m.id == id && *m != now).map(|m| *m = now.clone()).is_some()
        };
        if answered {
            self.show_reply(now);
            self.note_draft();
        }
    }

    /// The message with this id is gone: it is neither answered nor changed.
    /// What the user wrote stays.
    fn leave_about(&self, id: &str) {
        self.leave_edit_of(id);
        self.leave_reply_to(id);
    }

    pub(super) fn leave_reply_to(&self, id: &str) {
        let is_it = self.state.borrow().reply_to.as_ref().is_some_and(|m| m.id == id);
        if is_it {
            self.set_reply(None);
        }
    }

    /// Messages of the chat have changed: one of them may be the one that is
    /// answered or changed. A deletion for everyone is told like this.
    pub(super) fn see_about(&self, messages: &[Message]) {
        let about = self.about();
        let now = about.as_ref().and_then(|about| messages.iter().rfind(|m| m.id == about.id));
        if let (Some(about), Some(now)) = (about, now) {
            self.about_is(&about.id, now);
        }
    }

    fn about(&self) -> Option<Message> {
        let st = self.state.borrow();
        st.reply_to.clone().or_else(|| st.editing.as_ref().map(|editing| editing.message.clone()))
    }

    /// The messages came, and what is answered or changed was chosen before
    /// that, maybe days ago: it is looked at whether that is still there.
    pub(super) fn check_about(&self) {
        let Some(about) = self.about() else { return };
        let (found, more) = {
            let st = self.state.borrow();
            (st.items.iter().map(|item| &item.msg).find(|m| is_same(&about, m)).cloned(), st.store_more)
        };
        if let Some(now) = found {
            return self.about_is(&about.id, &now);
        }
        if !more {
            return self.leave_about(&about.id);
        }
        // Further back than what is loaded.
        let Some(key) = self.key() else { return };
        let before = Some(about.ts.saturating_add(1));
        let request = Request::GetMessages { account: key.0.clone(), chat: key.1.clone(), before, limit: PAGE };
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let Ok(Reply::Messages { messages, .. }) = client.request(request).await else { return };
            let Some(this) = weak.upgrade().filter(|this| this.is_still_current(&key)) else { return };
            match messages.iter().find(|m| is_same(&about, m)) {
                Some(now) => this.about_is(&about.id, now),
                None => this.leave_about(&about.id),
            }
        });
    }
}
