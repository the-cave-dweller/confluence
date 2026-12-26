//! What takes the place of something else: for a moment both are drawn, the new
//! one less and less transparent.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib};

use crate::motion;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Both {
        pub before: RefCell<Option<gdk::Paintable>>,
        pub now: RefCell<Option<gdk::Paintable>>,
        /// How much of the new one is seen, from 0 to 1.
        pub part: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Both {
        const NAME: &'static str = "ConfluenceBoth";
        type Type = super::Both;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for Both {}

    impl PaintableImpl for Both {
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            if let Some(before) = self.before.borrow().as_ref() {
                before.snapshot(snapshot, width, height);
            }
            if let (Some(now), Some(over)) = (self.now.borrow().as_ref(), snapshot.downcast_ref::<gtk::Snapshot>()) {
                over.push_opacity(self.part.get());
                now.snapshot(snapshot, width, height);
                over.pop();
            }
        }

        // The place is that of the new one from the start.
        fn intrinsic_width(&self) -> i32 {
            self.now.borrow().as_ref().map_or(0, |now| now.intrinsic_width())
        }

        fn intrinsic_height(&self) -> i32 {
            self.now.borrow().as_ref().map_or(0, |now| now.intrinsic_height())
        }

        fn intrinsic_aspect_ratio(&self) -> f64 {
            self.now.borrow().as_ref().map_or(0.0, |now| now.intrinsic_aspect_ratio())
        }
    }
}

glib::wrapper! {
    pub struct Both(ObjectSubclass<imp::Both>)
        @implements gdk::Paintable;
}

/// Has a picture show `now` in the place of what it shows, or of `before`.
pub fn show(picture: &gtk::Picture, before: Option<gdk::Paintable>, now: &impl IsA<gdk::Paintable>) {
    let now: gdk::Paintable = now.clone().upcast();
    let before = before.or_else(|| picture.paintable());
    if !motion::is_on() || before.is_none() {
        let first = before.is_none();
        picture.set_paintable(Some(&now));
        if first {
            motion::fade(picture);
        }
        return;
    }
    let both: Both = glib::Object::new();
    both.imp().before.replace(before);
    both.imp().now.replace(Some(now));
    picture.set_paintable(Some(&both));
    // One that has just been built is in sight only after this.
    let weak = picture.downgrade();
    glib::idle_add_local_once(move || {
        let Some(picture) = weak.upgrade() else { return };
        let shown = both.clone();
        let step = move |part| {
            shown.imp().part.set(part);
            shown.invalidate_contents();
        };
        let animation = motion::between(&picture, 0.0, 1.0, motion::QUICK, step);
        let end = {
            let (weak, both) = (picture.downgrade(), both.clone());
            move || {
                // Unless it shows something else by now.
                let ours = weak.upgrade().filter(|picture| picture.paintable().as_ref() == Some(both.upcast_ref()));
                if let (Some(picture), Some(now)) = (ours, both.imp().now.borrow().clone()) {
                    picture.set_paintable(Some(&now));
                }
            }
        };
        if animation.state() == adw::AnimationState::Playing {
            animation.connect_done(move |_| end());
        } else {
            end();
        }
    });
}

/// Lets `change` put something else in a widget that is the child of an
/// overlay: what it showed goes while that comes. The change itself is there at
/// once.
pub fn change(widget: &impl IsA<gtk::Widget>, change: impl FnOnce()) {
    let over = widget.parent().and_downcast::<gtk::Overlay>();
    let Some(over) = over.filter(|_| motion::is_on() && widget.is_mapped()) else { return change() };
    let before = gtk::WidgetPaintable::new(Some(widget)).current_image();
    change();
    let picture = gtk::Picture::builder().paintable(&before).accessible_role(gtk::AccessibleRole::Presentation).build();
    picture.set_can_target(false);
    over.add_overlay(&picture);
    // Beneath all else that lies over the widget.
    picture.insert_after(&over, Some(widget));
    motion::leave(&picture);
    motion::fade(widget);
}
