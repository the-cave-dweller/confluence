//! What the files on this device take, and when they leave it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::{ChatStorage, Content, StorageClass, StorageItem, StorageUsage};
use gtk::{gdk, glib};
use serde_json::{Value, json};

use super::pages::empty;
use super::rows::{Aged, Page, Row};
use super::{Choices, Dialog, View, leading};
use crate::bubbles::size_text;
use crate::explain::{explain, explain_text};
use crate::i18n::{tr, trf, trn};
use crate::paging::{self, Back};
use crate::{motion, one_file};

type Key = (String, String);

/// The days a file may stay. None is for good.
const DAYS: [u32; 6] = [0, 1, 3, 7, 30, 90];
/// The most the files may take, in MB. None is without a limit.
const CEILINGS: [u32; 5] = [0, 500, 1024, 2048, 5120];
/// Conversations in the list before all of them are asked for.
const FIRST: usize = 8;

/// The list with the one that is set, when it is another, in its place. None
/// comes first.
fn with_own<const N: usize>(all: [u32; N], now: &Value) -> Vec<u32> {
    let now = now.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or_default();
    let mut all = all.to_vec();
    if !all.contains(&now) {
        all.push(now);
        all.sort_unstable();
    }
    all
}

/// How long `days` is, in the words of the list.
fn period(days: u32) -> String {
    match days {
        1 => tr("1 day").to_string(),
        3 => tr("3 days").to_string(),
        7 => tr("1 week").to_string(),
        30 => tr("1 month").to_string(),
        90 => tr("3 months").to_string(),
        other => trf("{} days", &other.to_string()),
    }
}

fn days_name(days: u32) -> String {
    match days {
        0 => tr("Never").to_string(),
        1 => tr("After 1 day").to_string(),
        3 => tr("After 3 days").to_string(),
        7 => tr("After 1 week").to_string(),
        30 => tr("After 1 month").to_string(),
        90 => tr("After 3 months").to_string(),
        other => trf("After {} days", &other.to_string()),
    }
}

fn days_choices(now: &Value) -> Choices {
    with_own(DAYS, now).into_iter().map(|days| (json!(days), days_name(days))).collect()
}

fn ceiling_name(size: u32) -> String {
    match size {
        0 => tr("No limit").to_string(),
        size if size % 1024 == 0 => format!("{} GB", size / 1024),
        size => format!("{size} MB"),
    }
}

fn ceiling_choices(now: &Value) -> Choices {
    with_own(CEILINGS, now).into_iter().map(|size| (json!(size), ceiling_name(size))).collect()
}

fn aged_name(aged: Aged) -> &'static str {
    match aged {
        Aged::Images => tr("Pictures"),
        Aged::Videos => tr("Videos"),
        Aged::Voice => tr("Voice messages and audio"),
        Aged::Files => tr("Files"),
    }
}

/// What is asked before a change that deletes files at once.
#[derive(PartialEq, Debug)]
pub struct Question {
    pub heading: String,
    pub body: String,
}

/// Whether going from `now` to `chosen` has files leave that would have
/// stayed: a shorter time, less room, or any at all where there was none.
fn takes_more(now: &Value, chosen: &Value) -> bool {
    let number = |value: &Value| value.as_u64().filter(|n| *n > 0).unwrap_or(u64::MAX);
    number(chosen) < number(now)
}

/// The question a change needs, if any. The service deletes as soon as it is
/// told, and some networks do not give an old file again.
pub fn question(row: &Row, now: &Value, chosen: &Value) -> Option<Question> {
    if !matches!(row, Row::Keep(_) | Row::Ceiling) || !takes_more(now, chosen) {
        return None;
    }
    let number = chosen.as_u64().unwrap_or_default() as u32;
    let stay = tr("Messages stay. Files are downloaded again when you open them, if the network still has them.");
    Some(match row {
        Row::Keep(aged) => Question {
            heading: trf("Delete files older than {} now and from now on?", &period(number)),
            body: format!("{}\n\n{stay}", aged_name(*aged)),
        },
        _ => Question {
            heading: trf("Delete the oldest files now and from now on, to stay under {}?", &ceiling_name(number)),
            body: stay.to_string(),
        },
    })
}

fn class_name(class: StorageClass) -> &'static str {
    match class {
        StorageClass::Images => tr("Pictures"),
        StorageClass::Videos => tr("Videos"),
        StorageClass::Voice => tr("Voice messages and audio"),
        StorageClass::Files => tr("Files"),
        StorageClass::Stickers => tr("Stickers received"),
        StorageClass::Other => tr("Other files"),
        StorageClass::Previews => tr("Previews and avatars"),
        StorageClass::Library => tr("Sticker library"),
        StorageClass::History => tr("Messages and accounts"),
    }
}

/// The colour of a kind of files, always the same one.
fn class_color(class: StorageClass) -> &'static str {
    match class {
        StorageClass::Images => "#3584e4",
        StorageClass::Videos => "#9141ac",
        StorageClass::Voice => "#2ec27e",
        StorageClass::Files => "#e66100",
        StorageClass::Stickers => "#e5a50a",
        _ => "#77767b",
    }
}

fn files_text(files: u32) -> String {
    trn("1 file", "{} files", files as usize)
}

/// Every kind in the order of the list: the files that can be cleared, and
/// after them what stays.
fn kinds(usage: &StorageUsage) -> Vec<&StorageItem> {
    let of = |clearable: bool| usage.items.iter().filter(move |item| item.clearable == clearable);
    of(true).chain(of(false)).collect()
}

/// Those there is something of. The others are not shown.
fn usage_rows(usage: &StorageUsage) -> Vec<&StorageItem> {
    kinds(usage).into_iter().filter(|item| item.files > 0).collect()
}

/// Everything the program takes, in one size.
pub fn taken(usage: &StorageUsage) -> String {
    size_text(usage.items.iter().map(|item| item.bytes).sum())
}

/// What the service is asked to clear: the kinds that were ticked, and the
/// place in the list of ages.
fn clear_request(ticks: &[(StorageClass, bool)], which: u32) -> Request {
    let classes = ticks.iter().filter(|(_, on)| *on).map(|(class, _)| *class).collect();
    let older_than_days = [0, 7, 30].get(which as usize).copied().unwrap_or_default();
    Request::ClearStorage { classes, older_than_days, account: None }
}

/// What is told after something was cleared.
fn freed_text(freed: u64) -> String {
    if freed == 0 { tr("Nothing to clear").to_string() } else { trf("Freed {}", &size_text(freed)) }
}

fn dot(color: &'static str) -> gtk::DrawingArea {
    let dot = gtk::DrawingArea::new();
    dot.set_content_width(12);
    dot.set_content_height(12);
    dot.set_valign(gtk::Align::Center);
    dot.set_draw_func(move |_, cr, width, height| {
        let radius = f64::from(width.min(height)) / 2.0;
        cr.arc(f64::from(width) / 2.0, f64::from(height) / 2.0, radius, 0.0, std::f64::consts::TAU);
        paint(cr, color);
    });
    dot
}

fn paint(cr: &gtk::cairo::Context, color: &str) {
    if let Ok(color) = gdk::RGBA::parse(color) {
        cr.set_source_color(&color);
        let _ = cr.fill();
    }
}

/// Where the parts of the bar end, as shares of its length. One that is hardly
/// anything is still seen.
fn segments(sizes: &[u64], width: f64) -> Vec<f64> {
    const LEAST: f64 = 4.0;
    let all = sizes.iter().sum::<u64>().max(1) as f64;
    let wide: Vec<f64> = sizes.iter().map(|size| (*size as f64 / all * width).max(LEAST)).collect();
    let sum: f64 = wide.iter().sum::<f64>().max(1.0);
    wide.iter()
        .scan(0.0, |at, part| {
            *at += part / sum * width;
            Some(*at)
        })
        .collect()
}

/// The bar with a part for each kind that can be cleared, and what fills it.
fn bar() -> (adw::PreferencesRow, impl Fn(&[&StorageItem])) {
    let parts: Rc<RefCell<Vec<(u64, &'static str)>>> = Rc::default();
    let bar = gtk::DrawingArea::new();
    let (drawn, area) = (parts.clone(), bar.clone());
    bar.set_content_height(12);
    bar.set_hexpand(true);
    bar.set_draw_func(move |_, cr, width, height| {
        let (width, height) = (f64::from(width), f64::from(height));
        let radius = height / 2.0;
        // The ends are round.
        cr.arc(radius, radius, radius, 0.5 * std::f64::consts::PI, 1.5 * std::f64::consts::PI);
        cr.arc(width - radius, radius, radius, 1.5 * std::f64::consts::PI, 0.5 * std::f64::consts::PI);
        cr.close_path();
        cr.clip();
        let parts = drawn.borrow();
        let sizes: Vec<u64> = parts.iter().map(|(size, _)| *size).collect();
        let mut from = 0.0;
        for (to, (_, color)) in segments(&sizes, width).into_iter().zip(parts.iter()) {
            let gap = if to < width - 0.5 { 2.0 } else { 0.0 };
            cr.rectangle(from, 0.0, (to - from - gap).max(1.0), height);
            paint(cr, color);
            from = to;
        }
    });
    bar.add_css_class("storage-bar");
    let row = adw::PreferencesRow::new();
    row.set_activatable(false);
    row.set_focusable(false);
    row.set_child(Some(&bar));
    let shown = row.clone();
    let fill = move |items: &[&StorageItem]| {
        let some = items.iter().filter(|item| item.clearable && item.bytes > 0);
        *parts.borrow_mut() = some.map(|item| (item.bytes, class_color(item.class))).collect();
        shown.set_visible(items.iter().any(|item| item.clearable));
        area.queue_draw();
    };
    (row, fill)
}

fn size_label(bytes: u64) -> gtk::Label {
    let label = gtk::Label::new(Some(&size_text(bytes)));
    label.add_css_class("numeric");
    label.add_css_class("dim-label");
    label
}

/// A kind of files in the list.
struct Kind {
    class: StorageClass,
    row: adw::ActionRow,
    size: gtk::Label,
}

impl Kind {
    fn new(item: &StorageItem) -> Kind {
        let row = adw::ActionRow::new();
        row.set_title(class_name(item.class));
        if item.clearable {
            row.add_prefix(&dot(class_color(item.class)));
        } else {
            row.add_css_class("dim-label");
        }
        let size = size_label(0);
        row.add_suffix(&size);
        Kind { class: item.class, row, size }
    }

    fn show(&self, item: &StorageItem) {
        self.row.set_visible(item.files > 0);
        if item.clearable {
            self.row.set_subtitle(&files_text(item.files));
        }
        self.size.set_text(&size_text(item.bytes));
    }
}

/// One conversation of the list.
struct Conversation {
    row: adw::ExpanderRow,
    avatar: adw::Avatar,
    size: gtk::Label,
    keep: adw::SwitchRow,
    delete: adw::ActionRow,
    /// Its picture, as it was last asked for.
    face: RefCell<Option<String>>,
}

impl Dialog {
    pub(super) fn storage(&self) -> adw::PreferencesPage {
        let page = empty(Page::Storage);
        page.add(&self.on_this_device());
        page.add(&self.by_itself());
        page.add(&self.by_conversation());
        page
    }

    fn on_this_device(&self) -> adw::PreferencesGroup {
        let group = self.group(tr("On this device"), &[Row::Usage]);
        let busy = motion::busy(16);
        group.set_header_suffix(Some(&busy));
        let clear = leading(tr("Clear downloaded files…"));
        self.follow(&Row::Clear, &clear, "");
        let weak = self.me.clone();
        clear.connect_activated(move |_| {
            if let Some(this) = weak.upgrade() {
                this.ask_to_clear();
            }
        });
        let (bar, fill) = bar();
        let (free, room) = (adw::ActionRow::new(), size_label(0));
        free.set_title(tr("Free space"));
        free.add_css_class("dim-label");
        free.add_suffix(&room);
        let shown = group.clone();
        let rows: RefCell<Vec<Kind>> = RefCell::default();
        let listed: RefCell<Vec<gtk::Widget>> = RefCell::default();
        self.bind(move |view| {
            busy.set_visible(view.usage.is_none());
            let Some(usage) = &view.usage else { return };
            let items = kinds(usage);
            // They stay in their places from then on: one may have the focus.
            if !rows.borrow().iter().map(|kind| kind.class).eq(items.iter().map(|item| item.class)) {
                for row in listed.take() {
                    shown.remove(&row);
                }
                let now: Vec<Kind> = items.iter().map(|item| Kind::new(item)).collect();
                let mut all: Vec<gtk::Widget> = vec![bar.clone().upcast()];
                all.extend(now.iter().map(|kind| kind.row.clone().upcast()));
                all.extend([free.clone().upcast(), clear.clone().upcast()]);
                for row in &all {
                    shown.add(row);
                }
                *rows.borrow_mut() = now;
                *listed.borrow_mut() = all;
            }
            for (kind, item) in rows.borrow().iter().zip(&items) {
                kind.show(item);
            }
            fill(&usage_rows(usage));
            free.set_visible(usage.free.is_some());
            room.set_text(&size_text(usage.free.unwrap_or_default()));
        });
        group
    }

    /// Asks which files to clear.
    fn ask_to_clear(&self) {
        let Some(usage) = self.usage.borrow().clone() else { return };
        let list = adw::PreferencesGroup::new();
        let mut ticks = Vec::new();
        for item in usage_rows(&usage).into_iter().filter(|item| item.clearable) {
            let tick = gtk::CheckButton::new();
            tick.set_valign(gtk::Align::Center);
            // It is not said what they are.
            tick.set_active(item.class != StorageClass::Other);
            let row = adw::ActionRow::new();
            row.set_title(class_name(item.class));
            row.add_prefix(&tick);
            row.add_suffix(&size_label(item.bytes));
            row.set_activatable_widget(Some(&tick));
            list.add(&row);
            ticks.push((item.class, tick));
        }
        let which = adw::ComboRow::new();
        which.set_title(tr("Which"));
        which.set_model(Some(&gtk::StringList::new(&[tr("All of them"), tr("Older than a week"), tr("Older than a month")])));
        let ages = adw::PreferencesGroup::new();
        ages.add(&which);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.append(&list);
        content.append(&ages);

        let stay = tr("Messages stay. Files are downloaded again when you open them, if the network still has them.");
        // The question holds them for as long as it is there.
        let ticks = Rc::new(ticks);
        let (weak, ticked) = (self.me.clone(), ticks.clone());
        let alert = self.confirm(tr("Clear downloaded files?"), stay, tr("Clear"), move |sure| {
            let Some(this) = weak.upgrade().filter(|_| sure) else { return };
            let ticks: Vec<_> = ticked.iter().map(|(class, tick)| (*class, tick.is_active())).collect();
            this.clear(clear_request(&ticks, which.selected()));
        });
        alert.set_extra_child(Some(&content));
        // Nothing ticked is nothing to do.
        for (_, tick) in ticks.iter() {
            let (alert, all) = (alert.downgrade(), Rc::downgrade(&ticks));
            tick.connect_toggled(move |_| {
                if let (Some(alert), Some(all)) = (alert.upgrade(), all.upgrade()) {
                    alert.set_response_enabled("yes", all.iter().any(|(_, tick)| tick.is_active()));
                }
            });
        }
    }

    fn clear(&self, request: Request) {
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            match client.request(request).await {
                Ok(Reply::Storage { usage, freed }) => {
                    toast(freed_text(freed));
                    if let Some(this) = weak.upgrade() {
                        this.usage_is(usage);
                    }
                }
                Ok(_) => {}
                Err(e) => toast(explain(&e, "Could not free the space")),
            }
        });
    }

    /// When files leave without being asked to.
    fn by_itself(&self) -> adw::PreferencesGroup {
        let group = self.group(tr("Delete automatically"), &[Row::Ceiling]);
        group.set_description(Some(tr(
            "Files leave this device after the time you choose. Messages stay, and a file is downloaded again when you open it. WhatsApp keeps files for a limited time: an old one may not come back.",
        )));
        for aged in [Aged::Images, Aged::Videos, Aged::Voice, Aged::Files] {
            group.add(&self.choice(Row::Keep(aged), aged_name(aged), days_choices));
        }
        group.add(&self.switch(Row::IncludeSent, tr("Also files I sent"), ""));
        group.add(&self.choice(Row::Ceiling, tr("Keep at most"), ceiling_choices));
        group
    }

    /// The conversations with the most files.
    fn by_conversation(&self) -> adw::PreferencesGroup {
        let group = self.group(tr("By conversation"), &[Row::Conversations]);
        let all = adw::ActionRow::new();
        all.set_title(tr("Show all conversations"));
        all.set_activatable(true);
        all.add_suffix(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let every = Rc::new(Cell::new(false));
        let (weak, open) = (self.me.clone(), every.clone());
        all.connect_activated(move |_| {
            open.set(true);
            if let Some(this) = weak.upgrade() {
                this.refresh();
            }
        });
        let (shown, weak) = (group.clone(), self.me.clone());
        let rows: RefCell<HashMap<Key, Conversation>> = RefCell::default();
        let listed: RefCell<Vec<Key>> = RefCell::default();
        self.bind(move |view| {
            let (Some(this), Some(usage)) = (weak.upgrade(), &view.usage) else { return };
            let some = if every.get() { usage.chats.len() } else { usage.chats.len().min(FIRST) };
            let chats = &usage.chats[..some];
            let keys: Vec<Key> = chats.iter().map(|c| (c.account.clone(), c.chat.clone())).collect();
            let mut rows = rows.borrow_mut();
            if *listed.borrow() != keys {
                for key in listed.borrow().iter() {
                    shown.remove(&rows[key].row);
                }
                if all.parent().is_some() {
                    shown.remove(&all);
                }
                // Those that stay are kept as they are, open or closed.
                rows.retain(|key, _| keys.contains(key));
                for key in &keys {
                    let row = rows.entry(key.clone()).or_insert_with(|| this.conversation(key));
                    shown.add(&row.row);
                }
                shown.add(&all);
                *listed.borrow_mut() = keys;
            }
            all.set_visible(some < usage.chats.len());
            for chat in chats {
                if let Some(row) = rows.get(&(chat.account.clone(), chat.chat.clone())) {
                    this.show_conversation(row, chat, view);
                }
            }
        });
        group
    }

    fn conversation(&self, key: &Key) -> Conversation {
        let row = adw::ExpanderRow::new();
        row.set_use_markup(false);
        let avatar = adw::Avatar::new(36, None, true);
        row.add_prefix(&avatar);
        let size = size_label(0);
        row.add_suffix(&size);

        let keep = adw::SwitchRow::new();
        keep.set_title(tr("Keep the media of this conversation"));
        row.add_row(&keep);
        let (weak, of) = (self.me.clone(), key.clone());
        keep.connect_active_notify(move |keep| {
            if let Some(this) = weak.upgrade().filter(|this| !this.filling.get()) {
                this.keep_media(&of, keep.is_active());
            }
        });

        let delete = adw::ActionRow::new();
        delete.set_title(tr("Delete the files of this conversation"));
        delete.set_activatable(true);
        delete.add_css_class("error");
        // The list of its files is another matter for the service.
        delete.set_visible(self.client.has(feature::SEARCH));
        row.add_row(&delete);
        let (weak, of) = (self.me.clone(), key.clone());
        delete.connect_activated(move |delete| {
            if let Some(this) = weak.upgrade() {
                this.ask_to_empty(&of, delete);
            }
        });
        Conversation { row, avatar, size, keep, delete, face: RefCell::default() }
    }

    fn show_conversation(&self, shown: &Conversation, storage: &ChatStorage, view: &View) {
        let chat = self.window.upgrade().and_then(|window| window.chat(&storage.account, &storage.chat));
        // One that is not in the list goes by what the network calls it.
        let name = chat.as_ref().map(|c| c.name.as_str()).filter(|name| !name.is_empty()).unwrap_or(&storage.chat);
        shown.row.set_title(name);
        shown.row.set_subtitle(&files_text(storage.files));
        shown.avatar.set_text(Some(name));
        let face = chat.as_ref().and_then(|c| c.avatar.clone());
        if shown.face.replace(face.clone()) != face {
            let face = face.and_then(|path| gdk::Texture::from_filename(path).ok());
            shown.avatar.set_custom_image(face.as_ref());
        }
        shown.size.set_text(&size_text(storage.bytes));
        shown.keep.set_active(chat.is_some_and(|c| c.keep_media));
        // A paused account has its files here all the same.
        shown.delete.set_visible(self.client.has(feature::SEARCH) && view.account(&storage.account).is_some());
    }

    fn keep_media(&self, key: &Key, keep: bool) {
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        let request = Request::SetChatKeepMedia { account: key.0.clone(), chat: key.1.clone(), keep };
        glib::spawn_future_local(async move {
            if let Err(e) = client.request(request).await {
                toast(explain(&e, "Could not change the chat"));
                // The switch goes back to what the conversation has.
                if let Some(this) = weak.upgrade() {
                    this.refresh();
                }
            }
        });
    }

    fn ask_to_empty(&self, key: &Key, row: &adw::ActionRow) {
        let stay = tr("Messages stay. Files are downloaded again when you open them, if the network still has them.");
        let (weak, key, row) = (self.me.clone(), key.clone(), row.downgrade());
        self.confirm(tr("Delete the files of this conversation?"), stay, tr("Delete"), move |sure| {
            let Some(this) = weak.upgrade().filter(|_| sure) else { return };
            // Once at a time.
            let row = row.upgrade();
            if let Some(row) = &row {
                row.set_sensitive(false);
            }
            let key = key.clone();
            glib::spawn_future_local(async move {
                this.empty(&key).await;
                if let Some(row) = row {
                    row.set_sensitive(true);
                }
            });
        });
    }

    /// Deletes the files of a conversation, message by message, and says how
    /// much room that made.
    async fn empty(&self, key: &Key) {
        let taken = |usage: &StorageUsage| {
            usage.chats.iter().find(|c| (&c.account, &c.chat) == (&key.0, &key.1)).map_or(0, |c| c.bytes)
        };
        let before = self.usage.borrow().as_deref().map_or(0, taken);
        let refused = empty_chat(&self.client, key, one_file::is_ours).await;
        match self.client.request(Request::StorageUsage).await {
            Ok(Reply::Storage { usage, .. }) => {
                let freed = before.saturating_sub(taken(&usage));
                (self.toast)(match refused {
                    Some(error) if freed == 0 => explain_text(&error, "Could not delete the file"),
                    _ => freed_text(freed),
                });
                self.usage_is(usage);
            }
            Ok(_) => {}
            Err(e) => (self.toast)(explain(&e, "Could not load the list")),
        }
    }
}

/// Has every file of a conversation deleted that the service keeps, as `ours`
/// tells by its path. Gives what the service said of one it did not delete.
async fn empty_chat(client: &crate::client::Client, key: &Key, ours: fn(&str) -> bool) -> Option<String> {
    let (account, chat) = key.clone();
    let (mut back, mut refused) = (Back::default(), None);
    while let Some((before, before_id)) = back.ask() {
        let request = Request::ListMedia {
            account: account.clone(),
            chat: chat.clone(),
            kinds: Vec::new(),
            before,
            before_id,
            limit: paging::MEDIA,
        };
        let messages = match client.request(request).await {
            Ok(Reply::Messages { messages, more }) => {
                back.took(&messages, more);
                messages
            }
            Ok(_) => return refused,
            Err(e) => return Some(format!("{e:#}")),
        };
        for m in messages {
            let has_file = matches!(&m.content, Content::Media(media) if media.path.as_deref().is_some_and(ours));
            if !has_file {
                continue;
            }
            let request = Request::DropMedia { account: account.clone(), chat: chat.clone(), message: m.id };
            if let Err(e) = client.request(request).await {
                // One still to be sent needs its file, for one.
                log::info!("[ui] a file stays: {e:#}");
                refused = Some(format!("{e:#}"));
            }
        }
    }
    refused
}

#[cfg(test)]
mod tests {
    use confluence_core::model::{Media, MediaKind, Message};

    use super::*;
    use crate::client::tests::{Peer, on_a_loop};

    #[test]
    fn days_choices_round_trip() {
        let all: Vec<(Value, String)> = days_choices(&json!(0));
        let names: Vec<&str> = all.iter().map(|(_, name)| name.as_str()).collect();
        let known = ["Never", "After 1 day", "After 3 days", "After 1 week", "After 1 month", "After 3 months"].map(tr);
        assert_eq!(names, known);
        assert_eq!(all.iter().map(|(value, _)| value.clone()).collect::<Vec<_>>(), [0, 1, 3, 7, 30, 90].map(|days| json!(days)));
        // Another one is shown as it is, in its place, and kept.
        let odd = days_choices(&json!(14));
        assert_eq!(odd.len(), 7);
        assert_eq!(odd[4], (json!(14), trf("After {} days", "14")));
        for days in [0, 1, 3, 7, 30, 90, 14] {
            assert_eq!(days_choices(&json!(days)).iter().filter(|(value, _)| *value == json!(days)).count(), 1);
        }
    }

    #[test]
    fn ceiling_choices_round_trip() {
        let names = |now: u32| -> Vec<String> { ceiling_choices(&json!(now)).into_iter().map(|(_, name)| name).collect() };
        let none = tr("No limit");
        assert_eq!(names(0), [none, "500 MB", "1 GB", "2 GB", "5 GB"]);
        assert_eq!(names(2000), [none, "500 MB", "1 GB", "2000 MB", "2 GB", "5 GB"]);
        assert_eq!(ceiling_choices(&json!(2000))[3].0, json!(2000));
    }

    #[test]
    fn a_shorter_period_asks_first() {
        let asks = |now: u32, chosen: u32| question(&Row::Keep(Aged::Images), &json!(now), &json!(chosen));
        for (now, chosen) in [(0, 7), (30, 7)] {
            let asked = asks(now, chosen).expect("it deletes files");
            assert_eq!(asked.heading, trf("Delete files older than {} now and from now on?", tr("1 week")));
            assert_eq!(asked.body.lines().next(), Some(tr("Pictures")));
        }
        for (now, chosen) in [(7, 30), (7, 0), (7, 7), (0, 0)] {
            assert_eq!(asks(now, chosen), None, "{now} to {chosen}");
        }
        // Each of the four says which it is.
        let voice = question(&Row::Keep(Aged::Voice), &json!(0), &json!(14)).unwrap();
        assert!(voice.body.starts_with(tr("Voice messages and audio")));
        assert!(voice.heading.contains(&trf("{} days", "14")));
        // Nothing else that is set to a number asks.
        assert_eq!(question(&Row::IncludeSent, &json!(false), &json!(true)), None);
    }

    #[test]
    fn a_new_or_lower_ceiling_asks_first() {
        let asks = |now: u32, chosen: u32| question(&Row::Ceiling, &json!(now), &json!(chosen));
        for (now, chosen) in [(0, 500), (2000, 500)] {
            let asked = asks(now, chosen).expect("it deletes files");
            assert_eq!(asked.heading, trf("Delete the oldest files now and from now on, to stay under {}?", "500 MB"));
        }
        for (now, chosen) in [(500, 2000), (500, 0), (500, 500)] {
            assert_eq!(asks(now, chosen), None, "{now} to {chosen}");
        }
    }

    fn item(class: StorageClass, files: u32, clearable: bool) -> StorageItem {
        StorageItem { class, bytes: u64::from(files) * 1000, files, clearable }
    }

    #[test]
    fn usage_rows_skip_empty_classes_and_order_them() {
        use StorageClass::*;
        let usage = StorageUsage {
            items: vec![
                item(Previews, 4, false),
                item(Images, 2, true),
                item(Videos, 0, true),
                item(Other, 1, true),
                item(History, 3, false),
                item(Library, 0, false),
            ],
            ..Default::default()
        };
        assert_eq!(usage_rows(&usage).iter().map(|item| item.class).collect::<Vec<_>>(), [Images, Other, Previews, History]);
        assert_eq!(taken(&usage), "10 kB");
        assert!(usage_rows(&StorageUsage::default()).is_empty());
    }

    #[test]
    fn clear_request_from_the_dialog() {
        use StorageClass::*;
        let ticks = [(Images, true), (Videos, false), (Other, false), (Stickers, true)];
        for (which, days) in [(0, 0), (1, 7), (2, 30)] {
            let Request::ClearStorage { classes, older_than_days, account: None } = clear_request(&ticks, which) else { panic!() };
            assert_eq!((classes, older_than_days), (vec![Images, Stickers], days));
        }
        assert_eq!(freed_text(0), tr("Nothing to clear"));
        assert_eq!(freed_text(412_000_000), trf("Freed {}", "412 MB"));
    }

    #[test]
    fn every_part_of_the_bar_is_seen() {
        let ends = segments(&[1_000_000, 1, 500_000], 300.0);
        assert!((ends[2] - 300.0).abs() < 1e-6, "{ends:?}");
        assert!(ends[1] - ends[0] > 3.5, "{ends:?}");
        assert!(ends[0] > ends[2] - ends[1], "{ends:?}");
        assert!(segments(&[], 300.0).is_empty());
        assert_eq!(segments(&[5], 300.0), [300.0]);
    }

    #[test]
    fn only_the_files_of_the_service_are_deleted() {
        fn file(id: &str, ts: i64, path: Option<&str>) -> Message {
            let media = Media { kind: MediaKind::File, path: path.map(str::to_string), ..Default::default() };
            Message { id: id.into(), ts, content: Content::Media(media), ..Default::default() }
        }
        on_a_loop(async {
            let (client, peer) = Peer::meet(&[feature::STORAGE, feature::SEARCH]).await;
            let key = ("a".to_string(), "c".to_string());
            let work = glib::spawn_future_local(async move { empty_chat(&client, &key, |path| path.starts_with("/ours/")).await });
            let (id, request) = peer.asked().await;
            let Request::ListMedia { kinds, before: None, before_id: None, .. } = request else { panic!("{request:?}") };
            assert!(kinds.is_empty(), "every kind counts");
            let page = vec![file("m5", 50, Some("/ours/5")), file("m4", 40, Some("/home/me/4")), file("m3", 40, None)];
            peer.answer(id, Reply::Messages { messages: page, more: true });
            let (id, request) = peer.asked().await;
            assert!(matches!(&request, Request::DropMedia { message, .. } if message == "m5"), "{request:?}");
            peer.answer(id, Reply::Error { message: "it is still to be sent".into() });
            // And on with the page before it.
            let (id, request) = peer.asked().await;
            let Request::ListMedia { before: Some(40), before_id: Some(at), .. } = request else { panic!("{request:?}") };
            assert_eq!(at, "m3");
            peer.answer(id, Reply::Messages { messages: vec![file("m1", 10, Some("/ours/1"))], more: false });
            let (id, request) = peer.asked().await;
            assert!(matches!(&request, Request::DropMedia { message, .. } if message == "m1"), "{request:?}");
            peer.answer(id, Reply::Ok);
            assert_eq!(work.await.unwrap().as_deref(), Some("it is still to be sent"));
            assert!(peer.hears_nothing().await);
        });
    }
}
