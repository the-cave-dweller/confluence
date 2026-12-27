//! Answering a message by pulling its bubble to the right, or with a double
//! click of a mouse.

use std::cell::{Cell, RefCell};
use std::iter;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib, graphene};
use gtk::subclass::prelude::*;

use super::ChatView;
use crate::{links, message_menu, motion};

/// Movement after which it is plain where the finger goes. Less than what the
/// toolkit waits for before it goes back a page.
const CLAIM: f64 = 12.0;
/// How far the bubble goes, and from where on letting go answers it.
const LIMIT: f64 = 72.0;
const ANSWERS: f64 = 56.0;
/// The edge of the window is for going back.
const EDGE: f32 = 24.0;
const MARK: i32 = 32;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Row {
        /// What is pulled in it, and how far.
        pub pulled: RefCell<Option<gtk::Widget>>,
        pub by: Cell<f32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "ConfluenceMessageRow";
        type Type = super::Row;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Row {}
    impl BoxImpl for Row {}

    impl WidgetImpl for Row {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let by = self.by.get();
            let pulled = if by != 0.0 { self.pulled.borrow().clone() } else { None };
            let Some(pulled) = pulled else { return self.parent_snapshot(snapshot) };
            // Only drawn elsewhere: nothing is laid out again.
            let row = self.obj();
            let mut next = row.first_child();
            while let Some(child) = next {
                next = child.next_sibling();
                if child != pulled {
                    row.snapshot_child(&child, snapshot);
                    continue;
                }
                snapshot.save();
                snapshot.translate(&graphene::Point::new(by, 0.0));
                row.snapshot_child(&child, snapshot);
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    /// The row of a message, whose bubble can be pulled to the side.
    pub struct Row(ObjectSubclass<imp::Row>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Row {
    pub fn new() -> Row {
        glib::Object::builder().property("orientation", gtk::Orientation::Vertical).property("spacing", 6).build()
    }

    fn pull(&self, bubble: &gtk::Widget, by: f64) {
        let row = self.imp();
        *row.pulled.borrow_mut() = (by != 0.0).then(|| bubble.clone());
        row.by.set(by as f32);
        self.queue_draw();
    }
}

/// Where a finger that went this far goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Aim {
    Unclear,
    /// To the right: it pulls.
    Pulls,
    /// It scrolls, or something else.
    Elsewhere,
}

fn aim(dx: f64, dy: f64) -> Aim {
    if dx.hypot(dy) < CLAIM {
        Aim::Unclear
    } else if dx > 2.0 * dy.abs() {
        Aim::Pulls
    } else {
        Aim::Elsewhere
    }
}

/// How far the bubble is with the finger there. It starts from where it is
/// once it is plain that it is pulled.
fn follows(dx: f64) -> f64 {
    (dx - CLAIM).clamp(0.0, LIMIT)
}

fn answers(by: f64) -> bool {
    by >= ANSWERS
}

/// A message under the finger.
struct Pull {
    id: String,
    row: Row,
    bubble: gtk::Widget,
    /// How far it is, and whether the finger pulls it at all.
    by: Cell<f64>,
    on: Cell<bool>,
}

/// The circle that comes up where the bubble was.
pub fn mark() -> gtk::Image {
    let mark = gtk::Image::from_icon_name("mail-reply-sender-symbolic");
    mark.set_size_request(MARK, MARK);
    mark.set_halign(gtk::Align::Start);
    mark.set_valign(gtk::Align::Start);
    mark.add_css_class("reply-mark");
    mark.set_can_target(false);
    mark.set_visible(false);
    mark
}

impl ChatView {
    /// The message at a point of the list that can be answered, with its row
    /// and what holds its bubble. That of an album is its first one.
    fn at(&self, x: f64, y: f64) -> Option<(String, Row, gtk::Widget)> {
        if !self.answers() {
            return None;
        }
        let picked = self.list.pick(x, y, gtk::PickFlags::DEFAULT)?;
        let row = picked.ancestor(Row::static_type())?.downcast::<Row>().ok()?;
        let st = self.state.borrow();
        let item = st.items.iter().find(|item| item.row == row).filter(|item| message_menu::can_reply(&item.msg))?;
        Some((item.msg.id.clone(), row, item.holder.clone().upcast()))
    }

    /// Whether the card of a link is at a point of the list. It is a button,
    /// which takes a press for itself.
    fn is_card(&self, x: f64, y: f64) -> bool {
        let picked = self.list.pick(x, y, gtk::PickFlags::DEFAULT);
        iter::successors(picked, |widget| widget.parent()).any(|widget| widget.has_css_class("link-card"))
    }

    /// Whether a link in a text is at a point of the list.
    fn is_link(&self, x: f64, y: f64) -> bool {
        let label = self.list.pick(x, y, gtk::PickFlags::DEFAULT).and_downcast::<gtk::Label>();
        label.is_some_and(|label| {
            let point = self.list.compute_point(&label, &graphene::Point::new(x as f32, y as f32));
            point.is_some_and(|point| links::at(&label, f64::from(point.x()), f64::from(point.y())).is_some())
        })
    }

    /// Lets the messages be pulled and clicked twice.
    pub(super) fn listen_to_swipes(&self) {
        // On the card of a link the pull has to come before it, and anywhere
        // else after what is there: a player has a line of its own to pull.
        self.list.add_controller(self.pulls(true));
        self.list.add_controller(self.pulls(false));

        let clicks = gtk::GestureClick::new();
        clicks.set_button(gdk::BUTTON_PRIMARY);
        let weak = self.me.clone();
        clicks.connect_pressed(move |gesture, times, x, y| {
            let touch = gesture.current_event_device().is_some_and(|device| device.source() == gdk::InputSource::Touchscreen);
            if times != 2 || touch {
                return;
            }
            // The first of the two opened the link that is there.
            if let Some(this) = weak.upgrade().filter(|this| !this.is_link(x, y))
                && let Some(m) = this.at(x, y).and_then(|(id, ..)| this.message(&id))
            {
                this.set_reply(Some(m));
            }
        });
        self.list.add_controller(clicks);
    }

    /// What pulls the messages, from the card of a link in them or from
    /// anywhere else.
    fn pulls(&self, on_cards: bool) -> gtk::GestureDrag {
        let drag = gtk::GestureDrag::new();
        if on_cards {
            drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        }
        let held: Rc<RefCell<Option<Rc<Pull>>>> = Rc::default();
        let (weak, holds) = (self.me.clone(), held.clone());
        drag.connect_drag_begin(move |gesture, x, y| {
            holds.take();
            let Some(this) = weak.upgrade() else { return };
            let from = this.page.root().and_then(|root| this.list.compute_point(&root, &graphene::Point::new(x as f32, y as f32)));
            let found = from.filter(|from| from.x() >= EDGE && this.is_card(x, y) == on_cards).and_then(|_| this.at(x, y));
            match found {
                Some((id, row, bubble)) => {
                    holds.replace(Some(Rc::new(Pull { id, row, bubble, by: Cell::new(0.0), on: Cell::new(false) })));
                }
                None => {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
        let (weak, holds) = (self.me.clone(), held.clone());
        drag.connect_drag_update(move |gesture, dx, dy| {
            // Not borrowed any longer than this: to deny the finger ends the
            // drag at once, and what hears of that takes it out of there.
            let held = holds.borrow().clone();
            let (Some(this), Some(pull)) = (weak.upgrade(), held) else { return };
            if !pull.on.get() {
                match aim(dx, dy) {
                    Aim::Unclear => return,
                    Aim::Pulls => {
                        pull.on.set(true);
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        this.place_mark(&pull);
                    }
                    Aim::Elsewhere => {
                        gesture.set_state(gtk::EventSequenceState::Denied);
                        return;
                    }
                }
            }
            this.pull(&pull, follows(dx));
        });
        let (weak, holds) = (self.me.clone(), held.clone());
        drag.connect_drag_end(move |_, _, _| {
            let (Some(this), Some(pull)) = (weak.upgrade(), holds.take()) else { return };
            let chosen = answers(pull.by.get());
            this.let_go(&pull);
            // As it is by now.
            if let Some(m) = this.message(&pull.id).filter(|m| chosen && this.answers() && message_menu::can_reply(m)) {
                this.set_reply(Some(m));
            }
        });
        let weak = self.me.clone();
        drag.connect_cancel(move |_, _| {
            if let (Some(this), Some(pull)) = (weak.upgrade(), held.take()) {
                this.let_go(&pull);
            }
        });
        drag
    }

    /// Puts the circle at the height of the bubble, where that was.
    fn place_mark(&self, pull: &Pull) {
        let (Some(row), Some(bubble)) = (pull.row.compute_bounds(&self.over), pull.bubble.compute_bounds(&self.over)) else { return };
        let middle = (bubble.y() + bubble.height() / 2.0) as i32;
        let lowest = (self.over.height() - MARK).max(0);
        self.reply_mark.set_margin_start(row.x().max(0.0) as i32 + 8);
        self.reply_mark.set_margin_top((middle - MARK / 2).clamp(0, lowest));
        self.reply_mark.set_opacity(0.0);
        self.reply_mark.remove_css_class("ready");
        self.reply_mark.set_visible(true);
    }

    fn pull(&self, pull: &Pull, by: f64) {
        let before = pull.by.replace(by);
        pull.row.pull(&pull.bubble, by);
        self.reply_mark.set_opacity((by / ANSWERS).min(1.0));
        if answers(by) && !answers(before) {
            self.reply_mark.add_css_class("ready");
            motion::pop(&self.reply_mark);
        } else if !answers(by) {
            self.reply_mark.remove_css_class("ready");
        }
    }

    /// The bubble goes back to its place.
    fn let_go(&self, pull: &Pull) {
        self.reply_mark.set_visible(false);
        let from = pull.by.get();
        if from == 0.0 {
            return;
        }
        let (row, bubble) = (pull.row.downgrade(), pull.bubble.downgrade());
        let step = adw::CallbackAnimationTarget::new(move |by| {
            if let (Some(row), Some(bubble)) = (row.upgrade(), bubble.upgrade()) {
                row.pull(&bubble, by);
            }
        });
        let back = adw::TimedAnimation::new(&pull.row, from, 0.0, motion::NORMAL, step);
        back.set_easing(adw::Easing::EaseOutCubic);
        back.play();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finger_that_goes_to_the_right_pulls() {
        assert_eq!((aim(0.0, 0.0), aim(11.0, 0.0), aim(8.0, 8.0)), (Aim::Unclear, Aim::Unclear, Aim::Unclear));
        assert_eq!((aim(12.0, 0.0), aim(30.0, -14.0)), (Aim::Pulls, Aim::Pulls));
        // It scrolls, or goes the other way.
        for (dx, dy) in [(0.0, 12.0), (20.0, 10.0), (20.0, -11.0), (-30.0, 0.0)] {
            assert_eq!(aim(dx, dy), Aim::Elsewhere, "{dx} {dy}");
        }
    }

    #[test]
    fn a_bubble_goes_so_far_and_answers_a_little_before() {
        assert_eq!((follows(5.0), follows(CLAIM), follows(32.0)), (0.0, 0.0, 20.0));
        assert_eq!(follows(500.0), LIMIT);
        // The finger went back past where it began.
        assert_eq!(follows(-40.0), 0.0);
        assert!(!answers(follows(CLAIM + ANSWERS - 1.0)) && answers(follows(CLAIM + ANSWERS)) && answers(LIMIT));
    }
}
