//! Ways for files into the conversation: the button beside the entry, the
//! clipboard, and dragging them there. All of them lead to the preview.

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::anyhow;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::Message;

use super::ChatView;
use crate::i18n::{tr, trf};
use crate::send_preview::{self, Item, Send, Step};
use crate::sheet;

/// Where files go: the conversation the user was in when they were chosen,
/// whichever one is on screen by the time they leave.
pub(super) struct To {
    key: (String, String),
    name: String,
    /// The message they answer.
    reply: Option<Message>,
}

/// What the user looks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Looks,
    Files,
    Sounds,
}

impl Pick {
    fn label(self) -> &'static str {
        match self {
            Pick::Looks => tr("Photos and videos"),
            Pick::Files => tr("File"),
            Pick::Sounds => tr("Audio"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Pick::Looks => "folder-pictures-symbolic",
            Pick::Files => "text-x-generic-symbolic",
            Pick::Sounds => "audio-x-generic-symbolic",
        }
    }

    /// The types of files offered: all of them when there is none.
    fn types(self) -> &'static [&'static str] {
        match self {
            Pick::Looks => &["image/*", "video/*"],
            Pick::Files => &[],
            Pick::Sounds => &["audio/*"],
        }
    }
}

fn items_of(files: &[gio::File]) -> Vec<Item> {
    files.iter().filter_map(|file| Item::of_file(&file.path()?)).collect()
}

/// What is taken of something that was copied or dropped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Take {
    Files,
    Picture,
    Text,
}

/// Chooses among a list of files, a picture and a text. `files` is whether
/// any in the list is a file of this device: the address of a page, or of a
/// picture in it, comes as a list of files too.
fn take(files: Option<bool>, picture: bool, text: bool) -> Option<Take> {
    match files {
        Some(true) => Some(Take::Files),
        // The text is its address then.
        Some(false) if picture => Some(Take::Picture),
        // What is a text and a picture at once, as the cells of a table are,
        // was copied for the text.
        _ if text => Some(Take::Text),
        _ => picture.then_some(Take::Picture),
    }
}

/// What another program offers: in the clipboard, or to be dropped here.
enum Offer {
    Copied(gdk::Clipboard),
    Dropped(gdk::Drop),
}

enum Taken {
    Items(Vec<Item>),
    Text(String),
}

impl Offer {
    fn formats(&self) -> gdk::ContentFormats {
        let offered = match self {
            Offer::Copied(clipboard) => clipboard.formats(),
            Offer::Dropped(drop) => drop.formats(),
        };
        offered.union_deserialize_types()
    }

    async fn read<T: StaticType + for<'v> glib::value::FromValue<'v>>(&self) -> Option<T> {
        let (of, priority) = (T::static_type(), glib::Priority::DEFAULT);
        let value = match self {
            Offer::Copied(clipboard) => clipboard.read_value_future(of, priority).await,
            Offer::Dropped(drop) => drop.read_value_future(of, priority).await,
        };
        match value {
            Ok(value) => value.get().ok(),
            Err(e) => {
                log::warn!("[ui] reading what was pasted or dropped: {e}");
                None
            }
        }
    }

    /// Reads what is taken of it. No items are files that cannot be sent.
    async fn take(&self) -> Option<Taken> {
        let formats = self.formats();
        let (picture, text) = (formats.contains_type(gdk::Texture::static_type()), formats.contains_type(glib::Type::STRING));
        let mut files = None;
        if formats.contains_type(gdk::FileList::static_type()) {
            let list = self.read::<gdk::FileList>().await.map(|list| list.files()).unwrap_or_default();
            files = Some(list.iter().any(|file| file.path().is_some()));
            if take(files, picture, text) == Some(Take::Files) {
                return Some(Taken::Items(items_of(&list)));
            }
        }
        if take(files, picture, text) == Some(Take::Picture)
            && let Some(texture) = self.read::<gdk::Texture>().await
        {
            return Some(Taken::Items(vec![Item::of_picture(texture)]));
        }
        // Also when the picture did not come.
        if !text {
            return None;
        }
        self.read::<String>().await.filter(|text| !text.is_empty()).map(Taken::Text)
    }
}

impl ChatView {
    fn to(&self) -> Option<To> {
        if !self.writes() {
            return None;
        }
        let st = self.state.borrow();
        let chat = st.chat.as_ref()?;
        Some(To { key: (chat.account.clone(), chat.id.clone()), name: chat.name.clone(), reply: st.reply_to.clone() })
    }

    /// Asks what to attach.
    pub(super) fn attach(&self, button: &gtk::Button) {
        let column = sheet::column();
        column.add_css_class("attach");
        for what in [Pick::Looks, Pick::Files, Pick::Sounds] {
            let row = sheet::row(what.icon(), what.label());
            let weak = self.me.clone();
            row.connect_clicked(move |row| {
                sheet::dismiss(row);
                if let Some(this) = weak.upgrade() {
                    this.pick(what);
                }
            });
            column.append(&row);
        }
        sheet::open(button, None, column.upcast_ref(), || {});
    }

    fn pick(&self, what: Pick) {
        let Some(to) = self.to() else { return };
        let dialog = gtk::FileDialog::new();
        dialog.set_title(what.label());
        if !what.types().is_empty() {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(what.label()));
            for mime in what.types() {
                filter.add_mime_type(mime);
            }
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
            dialog.set_default_filter(Some(&filter));
        }
        let window = self.page.root().and_downcast::<gtk::Window>();
        let weak = self.me.clone();
        dialog.open_multiple(window.as_ref(), gio::Cancellable::NONE, move |result| {
            let Some(this) = weak.upgrade() else { return };
            match result {
                Ok(files) => {
                    let files: Vec<gio::File> = files.iter::<gio::File>().flatten().collect();
                    this.preview(to, items_of(&files), what == Pick::Files);
                }
                Err(e) if e.matches(gtk::DialogError::Dismissed) => {}
                Err(e) => log::warn!("[ui] choosing files: {e}"),
            }
        });
    }

    /// Shows what is about to be sent. `as_files` is whether pictures leave as
    /// files unless the user says otherwise.
    fn preview(&self, to: To, items: Vec<Item>, as_files: bool) {
        if items.is_empty() {
            (self.toast)(tr("Could not open the file").to_string());
            return;
        }
        let To { key, name, reply } = to;
        let send_files = self.client.has(feature::SEND_FILES);
        let (weak, reply, target) = (self.me.clone(), Rc::new(RefCell::new(reply)), key.clone());
        let send: Send = Rc::new(move |step| {
            let (weak, reply, key) = (weak.clone(), reply.clone(), target.clone());
            Box::pin(async move {
                let Some(this) = weak.upgrade() else { return Err(anyhow!("the conversation is gone")) };
                // The first one answers the message, and no other does.
                let replied = reply.borrow_mut().take();
                let key = this.state.borrow().called_now(&key);
                if this.is_current(&key.0, &key.1) {
                    this.sent();
                    let same = this.state.borrow().reply_to.as_ref().map(|m| &m.id) == replied.as_ref().map(|m| &m.id);
                    if same {
                        this.take_reply();
                    }
                }
                let (account, chat) = key.clone();
                let request = match step {
                    Step::Text(body) => {
                        Request::SendText { account, chat, body, reply_to: replied.as_ref().map(|m| m.id.clone()) }
                    }
                    Step::Files(mut selection) => {
                        selection.reply_to = replied.as_ref().map(|m| m.id.clone());
                        Request::SendFiles { account, chat, selection }
                    }
                    Step::Media(mut media) => {
                        media.reply_to = this.quoted_by_media(&account, replied.as_ref());
                        Request::SendMedia { account, chat, media: *media }
                    }
                };
                let sent = this.client.request(request).await;
                if sent.is_err() {
                    this.reply_again(&key, replied.clone());
                    *reply.borrow_mut() = replied;
                }
                sent.map(|_| ())
            })
        });
        let preview = send_preview::show(&self.page, (&key.0, &name), send_files, items, as_files, send);
        // Without a service that converts, only what is a voice message
        // already can leave as one.
        if !preview.has_sounds() || !self.client.has(feature::VOICE_GUARD) || !self.client.has(feature::SETTINGS) {
            return;
        }
        let client = self.client.clone();
        glib::spawn_future_local(async move {
            if let Ok(Reply::Settings { status, .. }) = client.request(Request::GetSettings).await {
                preview.set_converts(status.voice_converter.is_some());
            }
        });
    }

    /// Takes the files and the picture of the clipboard, if it may have any.
    /// Returns whether it does: the entry pastes a mere text by itself.
    fn paste(&self) -> bool {
        if self.is_text_only() {
            return false;
        }
        let offer = Offer::Copied(self.page.clipboard());
        let formats = offer.formats();
        let (picture, text) = (formats.contains_type(gdk::Texture::static_type()), formats.contains_type(glib::Type::STRING));
        if !formats.contains_type(gdk::FileList::static_type()) && take(None, picture, text) != Some(Take::Picture) {
            return false;
        }
        let Some(to) = self.to() else { return false };
        self.take_offer(to, offer);
        true
    }

    /// Shows the files or the picture of an offer before they are sent. A text
    /// goes where the user writes.
    fn take_offer(&self, to: To, offer: Offer) {
        let weak = self.me.clone();
        glib::spawn_future_local(async move {
            let taken = offer.take().await;
            if let Offer::Dropped(drop) = &offer {
                // Whoever drags waits for this.
                drop.finish(if taken.is_some() { gdk::DragAction::COPY } else { gdk::DragAction::empty() });
            }
            let Some(this) = weak.upgrade() else { return };
            match taken {
                Some(Taken::Items(items)) => this.preview(to, items, false),
                Some(Taken::Text(text)) if this.is_still_current(&to.key) => this.write(&text),
                Some(Taken::Text(_)) => {}
                None => this.preview(to, Vec::new(), false),
            }
        });
    }

    /// Puts a text at the cursor of the entry, in the place of what is
    /// selected there.
    fn write(&self, text: &str) {
        let buffer = self.entry.buffer();
        buffer.begin_user_action();
        buffer.delete_selection(true, true);
        buffer.insert_interactive_at_cursor(text, true);
        buffer.end_user_action();
        self.entry.scroll_mark_onscreen(&buffer.get_insert());
        self.entry.grab_focus();
    }

    /// Lets files be pasted and dropped here.
    pub(super) fn take_files(&self) {
        let weak = self.me.clone();
        self.entry.connect_paste_clipboard(move |entry| {
            if weak.upgrade().is_some_and(|this| this.paste()) {
                entry.stop_signal_emission_by_name("paste-clipboard");
            }
        });
        // The same with the focus anywhere else in the conversation.
        let keys = gtk::EventControllerKey::new();
        let weak = self.me.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let paste = matches!(key, gdk::Key::v | gdk::Key::V) && modifiers.contains(gdk::ModifierType::CONTROL_MASK);
            if paste && weak.upgrade().is_some_and(|this| !this.is_searching() && this.paste()) {
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.view.add_controller(keys);

        let files = gdk::ContentFormats::for_type(gdk::FileList::static_type()).union_deserialize_mime_types();
        let drop = gtk::DropTargetAsync::new(Some(files), gdk::DragAction::COPY);
        // Before the entry, which would take the names of the files as text.
        drop.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.me.clone();
        drop.connect_drag_enter(move |_, _, _, _| {
            let Some(this) = weak.upgrade() else { return gdk::DragAction::empty() };
            let Some(to) = this.to() else { return gdk::DragAction::empty() };
            this.drop_label.set_text(&trf("Drop to send to {}", &to.name));
            this.drop_frame.set_visible(true);
            gdk::DragAction::COPY
        });
        let weak = self.me.clone();
        drop.connect_drag_leave(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.drop_frame.set_visible(false);
            }
        });
        let weak = self.me.clone();
        drop.connect_drop(move |_, dropped, _, _| {
            let Some(this) = weak.upgrade() else { return false };
            this.drop_frame.set_visible(false);
            let Some(to) = this.to() else { return false };
            this.take_offer(to, Offer::Dropped(dropped.clone()));
            true
        });
        self.view.add_controller(drop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_no_file_and_a_picture_is_worth_more_than_its_address() {
        // Files, with their names as text and a picture of the only one.
        assert_eq!(take(Some(true), false, true), Some(Take::Files));
        assert_eq!(take(Some(true), true, true), Some(Take::Files));
        // A link: a list of files that has none, and a text.
        assert_eq!(take(Some(false), false, true), Some(Take::Text));
        // A picture of a web page, with its address in both forms.
        assert_eq!(take(Some(false), true, true), Some(Take::Picture));
        assert_eq!(take(Some(false), true, false), Some(Take::Picture));
        // The cells of a table, and a picture alone.
        assert_eq!(take(None, true, true), Some(Take::Text));
        assert_eq!(take(None, true, false), Some(Take::Picture));
        assert_eq!(take(Some(false), false, false), None);
        assert_eq!(take(None, false, false), None);
    }
}
