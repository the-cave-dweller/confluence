//! What the conversation shows around its messages: where the new ones begin,
//! of which day those are that are scrolled through, the way back to the end,
//! and that it is loading, failed or has nothing.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{glib, graphene};
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::Sticker;

use super::{ChatView, is_at_end, rows};
use crate::chat_row::count_text;
use crate::i18n::tr;
use crate::{album, bubbles, motion, pictures};

/// How far under the top the conversation opens at what is new.
const ABOVE_NEW: f64 = 80.0;
/// Loading is only worth a word when it takes longer than this.
pub const LATE: Duration = Duration::from_millis(200);
/// So far from its start the list says that there is no more to get there.
pub const NEAR_START: f64 = 200.0;
/// Frames until the messages of a chat that opens have their height.
const SETTLED: u32 = 3;
/// Most messages asked for at once to show the first unread one.
const MOST_NEW: u32 = 200;
/// Those before it that are shown with it.
const BEFORE_NEW: u32 = 10;
const GREETING: u32 = 72;
/// How long the day stays over the messages once they stand still.
const DATE_STAYS: Duration = Duration::from_millis(1500);
/// The room it takes there at the top.
const DATE_ROOM: f64 = 44.0;

/// How many messages a chat opens with.
pub fn first_page(unread: u32) -> u32 {
    rows::PAGE.max(unread.saturating_add(BEFORE_NEW).min(MOST_NEW))
}

/// What the conversation says besides its messages.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Says {
    #[default]
    Nothing,
    Loading,
    Failed,
    /// Nobody has written here.
    Empty,
}

/// What that comes from.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// There are no messages on the list.
    pub empty: bool,
    /// Something is on its way, and for how long.
    pub waits: Option<Duration>,
    pub failed: bool,
    /// The list is near its start, or has nothing to scroll.
    pub near_start: bool,
    /// There may be older messages, which come by themselves or are scrolled to.
    pub more: bool,
}

pub fn says(facts: Facts) -> Says {
    if facts.waits.is_some_and(|waits| waits >= LATE) {
        Says::Loading
    } else if facts.failed && (facts.empty || facts.near_start) {
        // Also while it is tried again, until that takes its time.
        Says::Failed
    } else if facts.empty && !facts.more && !facts.failed && facts.waits.is_none() {
        Says::Empty
    } else {
        Says::Nothing
    }
}

fn chip() -> gtk::Box {
    let chip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    chip.add_css_class("list-chip");
    chip.set_halign(gtk::Align::Center);
    chip.set_visible(false);
    chip
}

/// The widgets of all this. They lie over the messages, apart from the line
/// where the chat begins.
pub struct Places {
    /// The word on what is going on.
    pub loading: gtk::Box,
    pub failed: gtk::Button,
    pub greeting: gtk::Box,
    greetings: gtk::Box,
    /// The line before the first message there is.
    pub begins: gtk::Label,
    pub to_end: gtk::Revealer,
    pub button: gtk::Button,
    badge: gtk::Label,
    /// Messages that came while the end was out of sight.
    came: Cell<u32>,
    /// Shows where the messages begin that are new.
    pub strip: gtk::Label,
    /// The day of the messages at the top, and counts the times it was shown.
    date: gtk::Revealer,
    day: gtk::Label,
    dated: Cell<u32>,
}

impl Places {
    pub fn new() -> Places {
        let loading = chip();
        loading.set_can_target(false);
        let failed = gtk::Button::with_label(tr("Could not load. Try again"));
        failed.add_css_class("list-chip");
        failed.set_halign(gtk::Align::Center);
        failed.set_visible(false);

        let hello = gtk::Label::new(Some(tr("No messages yet. Say hello!")));
        hello.set_wrap(true);
        hello.set_justify(gtk::Justification::Center);
        let said = chip();
        said.append(&hello);
        said.set_visible(true);
        let greetings = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        greetings.set_halign(gtk::Align::Center);
        let greeting = gtk::Box::new(gtk::Orientation::Vertical, 12);
        greeting.set_halign(gtk::Align::Center);
        greeting.set_valign(gtk::Align::Center);
        greeting.append(&said);
        greeting.append(&greetings);
        greeting.set_visible(false);

        let begins = gtk::Label::new(Some(tr("This is where the chat begins")));
        begins.add_css_class("dim-label");
        begins.add_css_class("caption");
        begins.set_wrap(true);
        begins.set_justify(gtk::Justification::Center);
        begins.set_margin_bottom(6);
        begins.set_visible(false);

        let button = gtk::Button::from_icon_name("go-down-symbolic");
        button.set_tooltip_text(Some(tr("Go to the newest messages")));
        button.add_css_class("circular");
        button.add_css_class("to-end");
        // The count goes over its upper edge.
        button.set_margin_top(9);
        let badge = gtk::Label::new(None);
        badge.add_css_class("unread-badge");
        badge.add_css_class("numeric");
        badge.set_halign(gtk::Align::Center);
        badge.set_valign(gtk::Align::Start);
        badge.set_can_target(false);
        badge.set_visible(false);
        let over = gtk::Overlay::new();
        over.set_child(Some(&button));
        over.add_overlay(&badge);
        // The shadow needs a little room as well.
        let room = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        room.add_css_class("to-end-room");
        room.append(&over);
        let to_end = gtk::Revealer::new();
        to_end.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        to_end.set_transition_duration(motion::QUICK);
        to_end.set_halign(gtk::Align::End);
        to_end.set_valign(gtk::Align::End);
        to_end.set_child(Some(&room));
        to_end.set_can_target(false);

        let strip = gtk::Label::new(Some(tr("Unread messages")));
        strip.add_css_class("caption-heading");
        strip.add_css_class("unread-strip");
        strip.set_hexpand(true);

        let day = gtk::Label::new(None);
        day.add_css_class("caption-heading");
        day.add_css_class("date-chip");
        let date = gtk::Revealer::new();
        date.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        date.set_transition_duration(motion::NORMAL);
        date.set_halign(gtk::Align::Center);
        date.set_valign(gtk::Align::Start);
        date.set_child(Some(&day));
        date.set_can_target(false);
        let came = Cell::new(0);
        Places { loading, failed, greeting, greetings, begins, to_end, button, badge, came, strip, date, day, dated: Cell::new(0) }
    }

    /// Puts them over the messages.
    pub fn lie_over(&self, messages: &gtk::Overlay) {
        messages.add_overlay(&self.date);
        messages.add_overlay(&self.loading);
        messages.add_overlay(&self.failed);
        messages.add_overlay(&self.greeting);
        messages.add_overlay(&self.to_end);
    }

    fn count(&self, came: u32) {
        let before = self.came.replace(came);
        self.badge.set_text(&count_text(came));
        self.badge.set_visible(came > 0);
        if came > before {
            motion::pop(&self.badge);
        }
    }

    /// Shows the way to the end while that is not in sight.
    fn show_end(&self, away: bool) {
        if !away && self.came.get() > 0 {
            self.count(0);
        }
        self.to_end.set_can_target(away);
        self.to_end.set_reveal_child(away);
    }

    fn say(&self, says: Says, empty: bool) {
        // Where the messages would be, or where the older ones come in.
        let place = if empty { gtk::Align::Center } else { gtk::Align::Start };
        for chip in [self.loading.upcast_ref::<gtk::Widget>(), self.failed.upcast_ref()] {
            chip.set_valign(place);
        }
        let shows = |widget: &gtk::Widget, on: bool| {
            if on != widget.get_visible() {
                widget.set_visible(on);
                if on {
                    motion::fade(widget);
                }
            }
        };
        if says == Says::Loading && !self.loading.get_visible() {
            // One that was hidden before does not turn again.
            while let Some(old) = self.loading.first_child() {
                self.loading.remove(&old);
            }
            self.loading.append(&motion::busy_with(24, tr("Loading…"), gtk::Orientation::Horizontal));
        }
        shows(self.loading.upcast_ref(), says == Says::Loading);
        shows(self.failed.upcast_ref(), says == Says::Failed);
        shows(self.greeting.upcast_ref(), says == Says::Empty);
    }
}

impl ChatView {
    /// Where something is in what is scrolled, once it has a place there.
    pub(super) fn place_in(&self, widget: &impl IsA<gtk::Widget>) -> Option<graphene::Rect> {
        widget.compute_bounds(&self.canvas).filter(|place| place.height() > 0.0)
    }

    /// Says whether the conversation loads, failed or has nothing, whenever
    /// one of those may have changed.
    pub(super) fn say(&self) {
        let (facts, begins) = {
            let mut st = self.state.borrow_mut();
            let busy = st.fetching || st.target.is_some();
            if !busy {
                st.waits_since = None;
            } else if st.waits_since.is_none() {
                st.waits_since = Some(Instant::now());
                let weak = self.me.clone();
                glib::timeout_add_local_once(LATE, move || {
                    if let Some(this) = weak.upgrade() {
                        this.say();
                    }
                });
            }
            let adjustment = self.scroller.vadjustment();
            let near_start = adjustment.value() < NEAR_START || adjustment.upper() <= adjustment.page_size();
            let (empty, next) = (st.items.is_empty(), rows::next_page(st.store_more, st.net_more));
            // With nothing on the list, what is not asked for does not come.
            let more = if empty { rows::goes_on(next, st.fruitless) } else { next.is_some() };
            let facts = Facts { empty, waits: st.waits_since.map(|since| since.elapsed()), failed: st.failed, near_start, more };
            (facts, !empty && !more)
        };
        let says = says(facts);
        // Nobody greets in a group that was left.
        let says = if says == Says::Empty && !self.writes() { Says::Nothing } else { says };
        if says == Says::Empty && !self.places.greeting.get_visible() {
            self.offer_greetings();
        }
        self.places.say(says, facts.empty);
        if self.places.begins.get_visible() != begins {
            if begins && !self.stick.get() {
                self.hold_place();
            }
            self.places.begins.set_visible(begins);
        }
    }

    /// Says over the messages of which day they are, while they are scrolled
    /// and for a moment after that.
    pub(super) fn show_date(&self) {
        let places = &self.places;
        let day = self.day_on_top();
        if let Some(day) = &day {
            places.day.set_text(day);
        }
        places.date.set_reveal_child(day.is_some());
        let turn = places.dated.get().wrapping_add(1);
        places.dated.set(turn);
        let weak = self.me.clone();
        glib::timeout_add_local_once(DATE_STAYS, move || {
            if let Some(this) = weak.upgrade().filter(|this| this.places.dated.get() == turn) {
                this.places.date.set_reveal_child(false);
            }
        });
    }

    /// The day of the message at the top, unless that is in view as it is, or
    /// something else is said there.
    fn day_on_top(&self) -> Option<String> {
        if self.places.loading.get_visible() || self.places.failed.get_visible() || self.canvas.opacity() < 1.0 {
            return None;
        }
        let st = self.state.borrow();
        let top = self.scroller.vadjustment().value();
        // A message in the bubble of another one has that one's place.
        let begins = |at: usize| st.items[..=at].iter().rev().find_map(|item| self.place_in(&item.row)).map(|place| f64::from(place.y()));
        let (mut from, mut to) = (0, st.items.len());
        while from < to {
            let middle = (from + to) / 2;
            if begins(middle).is_none_or(|y| y <= top + DATE_ROOM) {
                from = middle + 1;
            } else {
                to = middle;
            }
        }
        let item = &st.items[from.checked_sub(1)?];
        let header = item.header.as_ref().and_then(|header| self.place_in(header));
        let seen = header.is_some_and(|place| f64::from(place.y() + place.height() / 2.0) > top);
        (!seen).then(|| bubbles::day_label(item.msg.ts))
    }

    /// The favourite stickers, to begin a conversation with one tap.
    fn offer_greetings(&self) {
        let row = &self.places.greetings;
        while let Some(old) = row.first_child() {
            row.remove(&old);
        }
        let turn = self.state.borrow().generation;
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let Ok(Reply::Stickers { stickers }) = client.request(Request::ListStickers).await else { return };
            let Some(this) = weak.upgrade().filter(|this| this.state.borrow().generation == turn) else { return };
            let row = &this.places.greetings;
            if row.first_child().is_none() {
                stickers.iter().filter(|sticker| sticker.favorite).take(3).for_each(|sticker| row.append(&this.greeting(sticker)));
            }
        });
    }

    fn greeting(&self, sticker: &Sticker) -> gtk::Button {
        let picture = gtk::Image::new();
        picture.set_pixel_size(GREETING as i32);
        let button = gtk::Button::new();
        button.set_child(Some(&picture));
        button.set_tooltip_text(Some(tr("Sticker")));
        for class in ["flat", "sticker-cell"] {
            button.add_css_class(class);
        }
        let (shown, path) = (picture.downgrade(), sticker.path.clone());
        glib::spawn_future_local(async move {
            let texture = pictures::thumbnail(path, GREETING * 2).await;
            if let (Some(shown), Some(texture)) = (shown.upgrade(), texture) {
                shown.set_paintable(Some(&texture));
            }
        });
        let (weak, id) = (self.me.clone(), sticker.id.clone());
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.send_sticker(id.clone());
            }
        });
        button
    }

    /// Shows the way to the end while that is out of sight.
    pub(super) fn look_at_end(&self) {
        let adjustment = self.scroller.vadjustment();
        let scrolls = adjustment.upper() > adjustment.page_size() && !self.state.borrow().items.is_empty();
        self.places.show_end(scrolls && !self.stick.get());
    }

    /// A message of somebody else came at the end of the list.
    pub(super) fn came(&self) {
        {
            // Those to be marked are counted from the end.
            let mut st = self.state.borrow_mut();
            if st.unread > 0 && st.marked.is_none() {
                st.unread += 1;
            }
        }
        if !self.stick.get() {
            self.places.count(self.places.came.get() + 1);
        }
    }

    /// Goes back to the end, and stays there.
    pub(super) fn go_to_end(&self) {
        self.stick.set(true);
        self.look_at_end();
        self.glide.to_end(&self.scroller, true);
    }

    /// Puts the strip over the first message that was not read, if that is
    /// loaded or there is none older. Returns whether there is one now.
    pub(super) fn mark_new(&self) -> bool {
        {
            let mut st = self.state.borrow_mut();
            let end = match &st.marked {
                Some(id) => st.items.iter().position(|item| item.msg.id == *id).unwrap_or(0),
                None => st.items.len(),
            };
            let received: Vec<bool> = st.items[..end].iter().map(|item| rows::is_received(&item.msg)).collect();
            if let Some((at, missing)) = rows::unread_place(&received, st.unread)
                && (missing == 0 || !st.store_more)
            {
                st.marked = Some(st.items[at].msg.id.clone());
                st.unread = missing;
            }
        }
        self.part_at_strip();
        self.places.strip.parent().is_some()
    }

    /// The strip goes over another message, or away. It parts the bubbles above
    /// it from those beneath, whoever sent them.
    fn part_at_strip(&self) {
        self.fix_groups();
        self.fix_faces();
        self.fix_strip();
    }

    /// Has the strip in the row of its message, which may be another one than
    /// before.
    pub(super) fn fix_strip(&self) {
        let strip = &self.places.strip;
        let row = {
            let st = self.state.borrow();
            st.marked_at().map(|at| {
                let item = &st.items[album::first_of(&st.messages(), at)];
                (item.row.clone(), item.header.clone())
            })
        };
        let there = strip.parent();
        if there.as_ref() == row.as_ref().map(|(row, _)| row.upcast_ref::<gtk::Widget>()) {
            return;
        }
        if let Some(before) = there.and_downcast::<gtk::Box>() {
            before.remove(strip);
        }
        if let Some((row, header)) = row {
            // Under the day, over the message.
            row.insert_child_after(strip, header.as_ref());
        }
    }

    /// What is new counts as seen.
    pub(super) fn drop_mark(&self) {
        {
            let mut st = self.state.borrow_mut();
            st.unread = 0;
            st.marked = None;
        }
        self.part_at_strip();
    }

    /// Brings the strip near the top, as soon as the messages have their
    /// height. Until then they are not seen.
    pub(super) fn go_to_new(&self) {
        self.stick.set(false);
        self.canvas.set_opacity(0.0);
        let turn = self.state.borrow().generation;
        let (weak, frames) = (self.me.clone(), Cell::new(0));
        self.list.add_tick_callback(move |_, _| {
            let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
            if this.state.borrow().generation != turn {
                this.canvas.set_opacity(1.0);
                return glib::ControlFlow::Break;
            }
            // The first one comes before the list is laid out.
            let frame = frames.replace(frames.get() + 1);
            if frame > 0
                && let Some(place) = this.place_in(&this.places.strip)
            {
                this.scroller.vadjustment().set_value(place.y() as f64 - ABOVE_NEW);
            }
            if frame < SETTLED {
                return glib::ControlFlow::Continue;
            }
            this.canvas.set_opacity(1.0);
            motion::fade(&this.canvas);
            // Where all of it fits nothing was scrolled, and so nobody told
            // that the end is in view.
            if is_at_end(&this.scroller.vadjustment()) {
                this.stick.set(true);
            }
            this.look_at_end();
            glib::ControlFlow::Break
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_opens_with_all_that_is_new_and_a_little_before() {
        assert_eq!((first_page(0), first_page(4), first_page(30)), (rows::PAGE, rows::PAGE, rows::PAGE));
        assert_eq!((first_page(50), first_page(5000), first_page(u32::MAX)), (60, MOST_NEW, MOST_NEW));
    }

    #[test]
    fn loading_is_said_when_it_takes_its_time() {
        let empty = Facts { empty: true, near_start: true, more: true, ..Facts::default() };
        let after = |ms, facts| says(Facts { waits: Some(Duration::from_millis(ms)), ..facts });
        assert_eq!((after(0, empty), after(199, empty), after(200, empty)), (Says::Nothing, Says::Nothing, Says::Loading));
        // The one that failed stays until the next try takes its time as well.
        let failed = Facts { failed: true, ..empty };
        assert_eq!((says(failed), after(10, failed), after(300, failed)), (Says::Failed, Says::Failed, Says::Loading));
    }

    #[test]
    fn a_failure_is_said_where_the_older_messages_would_come_in() {
        let failed = Facts { failed: true, more: true, ..Facts::default() };
        assert_eq!(says(failed), Says::Nothing);
        assert_eq!(says(Facts { near_start: true, ..failed }), Says::Failed);
        assert_eq!(says(Facts { empty: true, ..failed }), Says::Failed);
    }

    #[test]
    fn a_chat_is_empty_once_nobody_has_anything_older() {
        let empty = Facts { empty: true, near_start: true, ..Facts::default() };
        assert_eq!(says(empty), Says::Empty);
        assert_eq!(says(Facts { more: true, ..empty }), Says::Nothing);
        assert_eq!(says(Facts { waits: Some(Duration::ZERO), ..empty }), Says::Nothing);
        assert_eq!(says(Facts { empty: false, ..empty }), Says::Nothing);
    }
}
