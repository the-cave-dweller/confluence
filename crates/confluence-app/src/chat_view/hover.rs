//! The small bar beside the bubble under the pointer, with what is done most
//! with a message.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, glib, graphene};

use super::{ChatView, swipe};
use crate::i18n::tr;
use crate::message_menu::{self, Entry};
use crate::{fit, motion};

/// The bar is this high, and lies this far from the bubble.
const HEIGHT: i32 = 32;
const GAP: i32 = 6;
/// What is not worth the way to the middle of a bubble.
const LOW: f32 = 48.0;
/// After a scroll the bubbles are where they will be by this time, and not
/// before: the pointer is told of first.
const SETTLES: Duration = Duration::from_millis(150);

/// The bar, and the message that it is about.
pub struct HoverBar {
    pub root: gtk::Box,
    react: gtk::Button,
    reply: gtk::Button,
    about: RefCell<Option<About>>,
    /// It stays where it is: something that it opened is on screen.
    stays: Cell<bool>,
    scrolled: Cell<Option<Instant>>,
}

struct About {
    message: String,
    ours: bool,
    bubble: glib::WeakRef<gtk::Widget>,
}

/// A place for the bar over the messages.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Spot {
    x: i32,
    y: i32,
}

/// Where the bar goes for a bubble, in a list of this width: beside it, on the
/// side where the list goes on, or on its corner where there is no room. `ours`
/// is of a bubble at the right.
fn spot(bubble: &graphene::Rect, ours: bool, bar: i32, width: i32) -> Spot {
    let (left, right) = (bubble.x() as i32, (bubble.x() + bubble.width()) as i32);
    let beside = if ours { left - GAP - bar } else { right + GAP };
    let fits = beside >= 0 && beside + bar <= width;
    let y = if bubble.height() <= LOW { bubble.y() + (bubble.height() - HEIGHT as f32) / 2.0 } else { bubble.y() + 4.0 };
    if fits {
        return Spot { x: beside, y: y as i32 };
    }
    let corner = if ours { left + GAP } else { right - GAP - bar };
    Spot { x: corner.clamp(0, (width - bar).max(0)), y: bubble.y() as i32 - HEIGHT / 2 }
}

/// Whether the pointer is still about a bubble: on it, or on its way to the
/// bar.
fn is_about(bubble: &graphene::Rect, bar: Option<(Spot, i32)>, x: f64, y: f64) -> bool {
    let (x, y) = (x as f32, y as f32);
    let on = |left: f32, top: f32, right: f32, bottom: f32| (left..=right).contains(&x) && (top..=bottom).contains(&y);
    let (left, top) = (bubble.x(), bubble.y());
    let (right, bottom) = (left + bubble.width(), top + bubble.height());
    if on(left, top, right, bottom) {
        return true;
    }
    bar.is_some_and(|(spot, wide)| {
        let (from, to) = (spot.x as f32, (spot.x + wide) as f32);
        on(from.min(right), spot.y as f32, to.max(left), (spot.y + HEIGHT) as f32)
    })
}

impl HoverBar {
    pub fn new() -> HoverBar {
        let button = |icon: &str, tip: &str| {
            let button = gtk::Button::from_icon_name(icon);
            button.set_tooltip_text(Some(tip));
            // The one who writes goes on writing.
            button.set_focusable(false);
            button.add_css_class("flat");
            button.add_css_class("circular");
            button
        };
        let react = button("face-smile-symbolic", tr("React"));
        let reply = button("mail-reply-sender-symbolic", tr("Reply"));
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        root.append(&react);
        root.append(&reply);
        root.set_halign(gtk::Align::Start);
        root.set_valign(gtk::Align::Start);
        for class in ["osd", "hover-bar"] {
            root.add_css_class(class);
        }
        root.set_visible(false);
        HoverBar { root, react, reply, about: RefCell::default(), stays: Cell::new(false), scrolled: Cell::default() }
    }

    fn message(&self) -> Option<String> {
        self.about.borrow().as_ref().map(|about| about.message.clone())
    }

    fn hide(&self) {
        if !self.stays.get() {
            self.about.take();
            self.root.set_visible(false);
        }
    }

    fn spot(&self) -> Spot {
        Spot { x: self.root.margin_start(), y: self.root.margin_top() }
    }
}

impl ChatView {
    /// Has the bar come up beside the bubble that the pointer is on.
    pub(super) fn listen_to_pointer(&self) {
        let pointer = gtk::EventControllerMotion::new();
        let weak = self.me.clone();
        pointer.connect_motion(move |pointer, x, y| {
            let Some(this) = weak.upgrade() else { return };
            // A bubble that is pulled aside goes under the bar.
            if pointer.current_event_state().contains(gdk::ModifierType::BUTTON1_MASK) {
                return this.hover.hide();
            }
            this.point_at(x, y);
        });
        let weak = self.me.clone();
        pointer.connect_leave(move |_| {
            if let Some(this) = weak.upgrade() {
                this.hover.hide();
            }
        });
        self.over.add_controller(pointer);
        // It would stay where the bubble was.
        let weak = self.me.clone();
        self.scroller.vadjustment().connect_value_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.hover.scrolled.set(Some(Instant::now()));
                this.hover.hide();
            }
        });
        let weak = self.me.clone();
        self.hover.reply.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let message = this.hover.message().and_then(|id| this.message(&id));
            this.hover.hide();
            if let Some(m) = message.filter(|m| this.answers() && message_menu::can_reply(m)) {
                this.set_reply(Some(m));
            }
        });
        let weak = self.me.clone();
        self.hover.react.connect_clicked(move |button| {
            if let Some(this) = weak.upgrade() {
                this.offer_reactions(button);
            }
        });
    }

    fn point_at(&self, x: f64, y: f64) {
        if self.hover.stays.get() {
            return;
        }
        let settling = self.hover.scrolled.get().is_some_and(|at| at.elapsed() < SETTLES);
        if settling || !fit::is_wide() {
            return self.hover.hide();
        }
        let now = {
            let about = self.hover.about.borrow();
            about.as_ref().and_then(|about| {
                let bubble = about.bubble.upgrade().filter(|bubble| bubble.is_mapped())?;
                Some((bubble.compute_bounds(&self.over)?, about.ours))
            })
        };
        if let Some((bounds, ours)) = now
            && is_about(&bounds, Some((self.hover.spot(), self.hover.root.width())), x, y)
        {
            // What came above it may have moved it.
            return self.lay_beside(&bounds, ours);
        }
        self.hover.hide();
        if let Some((message, bubble)) = self.bubble_at(x, y) {
            self.hover_over(message, &bubble);
        }
    }

    /// The bubble at a point over the messages, and the id of what it shows.
    fn bubble_at(&self, x: f64, y: f64) -> Option<(String, gtk::Widget)> {
        let at = self.over.compute_point(&self.list, &graphene::Point::new(x as f32, y as f32))?;
        let picked = self.list.pick(f64::from(at.x()), f64::from(at.y()), gtk::PickFlags::DEFAULT)?;
        let row = picked.ancestor(swipe::Row::static_type())?.downcast::<swipe::Row>().ok()?;
        let st = self.state.borrow();
        let item = st.items.iter().find(|item| item.row == row)?;
        let bubble: gtk::Widget = item.bubble.as_ref()?.group.as_ref()?.bubble.clone().upcast();
        let on_it = bubble.compute_bounds(&self.over).is_some_and(|bounds| is_about(&bounds, None, x, y));
        on_it.then(|| (item.msg.id.clone(), bubble))
    }

    fn hover_over(&self, id: String, bubble: &gtk::Widget) {
        let Some(m) = self.message(&id) else { return };
        let (react, reply) = (!self.is_text_only() && message_menu::is_reactable(&m), self.answers() && message_menu::can_reply(&m));
        let Some(bounds) = bubble.compute_bounds(&self.over).filter(|_| react || reply) else { return };
        self.hover.react.set_visible(react);
        self.hover.reply.set_visible(reply);
        self.hover.root.set_visible(true);
        self.lay_beside(&bounds, m.outgoing);
        *self.hover.about.borrow_mut() = Some(About { message: id, ours: m.outgoing, bubble: bubble.downgrade() });
        motion::fade(&self.hover.root);
    }

    fn lay_beside(&self, bubble: &graphene::Rect, ours: bool) {
        let root = &self.hover.root;
        // Where it was last counts as a part of it.
        let wide = root.measure(gtk::Orientation::Horizontal, -1).1 - root.margin_start();
        let spot = spot(bubble, ours, wide, self.over.width());
        // Half of a bubble may be out of sight.
        let lowest = (self.over.height() - HEIGHT).max(0);
        root.set_margin_start(spot.x.max(0));
        root.set_margin_top(spot.y.clamp(0, lowest));
    }

    fn offer_reactions(&self, button: &gtk::Button) {
        let Some(id) = self.hover.message() else { return };
        let Some((m, row, _)) = self.now(&id) else { return };
        let below = graphene::Point::new(button.width() as f32 / 2.0, button.height() as f32);
        let Some(at) = button.compute_point(&row, &below) else { return };
        let at = (f64::from(at.x()), f64::from(at.y()));
        self.hover.stays.set(true);
        let (weak, closed) = (self.me.clone(), self.me.clone());
        let choose = move |choice| {
            if let Some(this) = weak.upgrade() {
                this.choose(&id, at, choice);
            }
        };
        message_menu::show_reactions(&row, at, &m, choose, move || {
            if let Some(this) = closed.upgrade() {
                this.hover.stays.set(false);
                this.hover.hide();
            }
        });
    }

    /// Changes the text of the last message of the user that can still be
    /// changed.
    pub(super) fn edit_last(&self) -> bool {
        let last = {
            let st = self.state.borrow();
            st.items.iter().rev().map(|item| item.msg.clone()).filter(|m| m.outgoing).collect::<Vec<_>>()
        };
        let last = last.into_iter().find(|m| message_menu::entries(m, &self.gates(m)).contains(&Entry::Edit));
        let Some(m) = last else { return false };
        let text = message_menu::text_of(&m).unwrap_or_default().to_string();
        self.start_edit(m, &text);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: i32 = 66;

    fn bubble(x: f32, y: f32, width: f32, height: f32) -> graphene::Rect {
        graphene::Rect::new(x, y, width, height)
    }

    #[test]
    fn the_bar_is_where_the_list_goes_on() {
        let theirs = bubble(40.0, 100.0, 200.0, 36.0);
        assert_eq!(spot(&theirs, false, BAR, 700), Spot { x: 246, y: 102 });
        let ours = bubble(400.0, 100.0, 280.0, 200.0);
        assert_eq!(spot(&ours, true, BAR, 700), Spot { x: 400 - GAP - BAR, y: 104 });
        // Without room it lies on the corner.
        assert_eq!(spot(&bubble(8.0, 100.0, 340.0, 60.0), false, BAR, 360), Spot { x: 348 - GAP - BAR, y: 84 });
        assert_eq!(spot(&bubble(8.0, 100.0, 340.0, 60.0), true, BAR, 360), Spot { x: 14, y: 84 });
    }

    #[test]
    fn the_pointer_can_go_from_the_bubble_to_the_bar() {
        let theirs = bubble(40.0, 100.0, 200.0, 36.0);
        let place = Some((spot(&theirs, false, BAR, 700), BAR));
        assert!(is_about(&theirs, place, 100.0, 110.0));
        // On the way, and on the bar.
        assert!(is_about(&theirs, place, 243.0, 110.0) && is_about(&theirs, place, 300.0, 110.0));
        assert!(!is_about(&theirs, place, 330.0, 110.0) && !is_about(&theirs, place, 100.0, 150.0));
        // Without a bar only the bubble counts.
        assert!(!is_about(&theirs, None, 243.0, 110.0));
        let ours = bubble(400.0, 100.0, 280.0, 36.0);
        let place = Some((spot(&ours, true, BAR, 700), BAR));
        assert!(is_about(&ours, place, 396.0, 110.0) && is_about(&ours, place, 340.0, 110.0));
        assert!(!is_about(&ours, place, 300.0, 110.0));
    }
}
