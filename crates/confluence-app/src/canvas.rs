//! A picture that can be looked at closely: fitted to its place, enlarged
//! and moved about.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, gsk};

use crate::motion;

/// How many times larger than fitted a picture can be made.
pub const CLOSEST: f64 = 8.0;

/// The size of a picture of `own` size that fills `room` one way and fits in
/// it the other.
fn fitted(own: (f64, f64), room: (f64, f64)) -> (f64, f64) {
    if own.0 <= 0.0 || own.1 <= 0.0 {
        return room;
    }
    let scale = (room.0 / own.0).min(room.1 / own.1);
    (own.0 * scale, own.1 * scale)
}

/// How far a picture may be off the middle: as far as it is longer than its
/// place, so that its edge never leaves the edge of the place.
fn held(off: f64, length: f64, room: f64) -> f64 {
    let spare = ((length - room) / 2.0).max(0.0);
    off.clamp(-spare, spare)
}

/// Where the middle of the picture goes for the point under the fingers to
/// stay there, when it grows from `from` to `to` times its fitted size.
/// `point` and `off` are measured from the middle of the place.
fn about(point: f64, off: f64, from: f64, to: f64) -> f64 {
    point - (point - off) * to / from
}

mod imp {
    use super::*;

    pub struct Canvas {
        pub picture: gtk::Picture,
        pub own: Cell<(f64, f64)>,
        pub zoom: Cell<f64>,
        pub off: Cell<(f64, f64)>,
        /// Moved by a finger: aside to turn the page, or down to close.
        pub slide: Cell<f64>,
        pub fall: Cell<f64>,
        /// On its way to another size.
        pub goes: RefCell<Option<adw::Animation>>,
    }

    impl Default for Canvas {
        fn default() -> Self {
            Canvas {
                picture: gtk::Picture::new(),
                own: Cell::new((0.0, 0.0)),
                zoom: Cell::new(1.0),
                off: Cell::new((0.0, 0.0)),
                slide: Cell::new(0.0),
                fall: Cell::new(0.0),
                goes: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "ConfluenceCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {
        fn constructed(&self) {
            self.parent_constructed();
            self.picture.set_can_shrink(true);
            self.picture.set_content_fit(gtk::ContentFit::Fill);
            self.picture.set_can_target(false);
            self.picture.set_parent(&*self.obj());
            self.obj().set_overflow(gtk::Overflow::Hidden);
        }

        fn dispose(&self) {
            self.picture.unparent();
        }
    }

    impl WidgetImpl for Canvas {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            // It takes the room there is; the picture wants to be asked.
            self.picture.measure(orientation, -1);
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let room = (width as f64, height as f64);
            let (wide, tall) = fitted(self.own.get(), room);
            let (wide, tall) = (wide * self.zoom.get(), tall * self.zoom.get());
            let off = (held(self.off.get().0, wide, room.0), held(self.off.get().1, tall, room.1));
            self.off.set(off);
            let x = (room.0 - wide) / 2.0 + off.0 + self.slide.get();
            let y = (room.1 - tall) / 2.0 + off.1 + self.fall.get();
            let to = gsk::Transform::new().translate(&graphene::Point::new(x as f32, y as f32));
            self.picture.allocate(wide.round().max(1.0) as i32, tall.round().max(1.0) as i32, -1, Some(to));
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Canvas {
    pub fn new() -> Canvas {
        let canvas: Canvas = glib::Object::new();
        canvas.set_hexpand(true);
        canvas.set_vexpand(true);
        canvas
    }

    pub fn picture(&self) -> gtk::Picture {
        self.imp().picture.clone()
    }

    /// Sets the size of what is shown, in its own pixels.
    pub fn set_own_size(&self, width: f64, height: f64) {
        if self.imp().own.replace((width, height)) != (width, height) {
            self.queue_allocate();
        }
    }

    pub fn zoom(&self) -> f64 {
        self.imp().zoom.get()
    }

    /// Whether more than the fitted size is shown.
    pub fn is_close(&self) -> bool {
        self.zoom() > 1.001
    }

    /// Enlarges to `zoom` times the fitted size, around a point of the
    /// widget; without one, around the middle of the picture.
    pub fn set_zoom(&self, zoom: f64, point: Option<(f64, f64)>) {
        self.stop();
        let to = zoom.clamp(1.0, CLOSEST);
        self.put(to, self.placed(to, point));
    }

    /// Where the middle of the picture is once it is enlarged like that.
    fn placed(&self, to: f64, point: Option<(f64, f64)>) -> (f64, f64) {
        let (from, (x, y)) = (self.zoom(), self.offset());
        match point {
            Some((px, py)) => {
                let (px, py) = (px - self.width() as f64 / 2.0, py - self.height() as f64 / 2.0);
                (about(px, x, from, to), about(py, y, from, to))
            }
            None => (x * to / from, y * to / from),
        }
    }

    fn put(&self, zoom: f64, off: (f64, f64)) {
        self.imp().zoom.set(zoom);
        self.imp().off.set(off);
        self.queue_allocate();
    }

    /// The same on the way there: the size and the place change together.
    fn go_to_zoom(&self, zoom: f64, point: Option<(f64, f64)>) {
        self.stop();
        let to = zoom.clamp(1.0, CLOSEST);
        let room = (self.width() as f64, self.height() as f64);
        let (wide, tall) = fitted(self.imp().own.get(), room);
        let (x, y) = self.placed(to, point);
        let end = (held(x, wide * to, room.0), held(y, tall * to, room.1));
        let (from, start) = (self.zoom(), self.offset());
        let weak = self.downgrade();
        let step = move |part: f64| {
            let between = |from: f64, to: f64| from + (to - from) * part;
            if let Some(canvas) = weak.upgrade() {
                canvas.put(between(from, to), (between(start.0, end.0), between(start.1, end.1)));
            }
        };
        self.imp().goes.replace(Some(motion::between(self, 0.0, 1.0, motion::SLOW, step)));
    }

    /// It stays as it is now.
    fn stop(&self) {
        if let Some(goes) = self.imp().goes.take() {
            goes.pause();
        }
    }

    /// Between fitted and one pixel of the picture for each of the screen.
    /// One that is not larger than its place goes to twice its size.
    pub fn toggle_zoom(&self, point: (f64, f64)) {
        if self.is_close() {
            self.go_to_zoom(1.0, None);
            return;
        }
        let own = self.imp().own.get();
        let (wide, _) = fitted(own, (self.width() as f64, self.height() as f64));
        let whole = if wide > 0.0 { own.0 / self.scale_factor() as f64 / wide } else { 1.0 };
        self.go_to_zoom(if whole > 1.1 { whole } else { 2.0 }, Some(point));
    }

    pub fn offset(&self) -> (f64, f64) {
        self.imp().off.get()
    }

    /// Moves an enlarged picture; its edges stop at those of the place.
    pub fn move_to(&self, off: (f64, f64)) {
        self.stop();
        self.imp().off.set(off);
        self.queue_allocate();
    }

    /// Moves the picture aside while a finger turns the page.
    pub fn slide(&self, by: f64) {
        if self.imp().slide.replace(by) != by {
            self.queue_allocate();
        }
    }

    pub fn slid(&self) -> f64 {
        self.imp().slide.get()
    }

    /// Moves it down while a finger takes it away.
    pub fn fall(&self, by: f64) {
        if self.imp().fall.replace(by) != by {
            self.queue_allocate();
        }
    }

    pub fn fallen(&self) -> f64 {
        self.imp().fall.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fills_its_place_one_way() {
        assert_eq!(fitted((1280.0, 960.0), (400.0, 760.0)), (400.0, 300.0));
        assert_eq!(fitted((960.0, 1280.0), (1100.0, 640.0)), (480.0, 640.0));
        // A small one is made larger.
        assert_eq!(fitted((32.0, 24.0), (400.0, 760.0)), (400.0, 300.0));
        assert_eq!(fitted((0.0, 0.0), (400.0, 760.0)), (400.0, 760.0));
    }

    #[test]
    fn an_edge_never_leaves_the_edge_of_the_place() {
        assert_eq!(held(500.0, 800.0, 400.0), 200.0);
        assert_eq!(held(-500.0, 800.0, 400.0), -200.0);
        assert_eq!(held(50.0, 800.0, 400.0), 50.0);
        // One shorter than its place stays in the middle.
        assert_eq!(held(50.0, 300.0, 400.0), 0.0);
    }

    #[test]
    fn the_point_under_the_fingers_stays_there() {
        // A point 100 right of the middle, of a picture in the middle.
        let off = about(100.0, 0.0, 1.0, 2.0);
        assert_eq!(off, -100.0);
        // The same point of the picture is now 200 from its middle.
        assert_eq!(off + 200.0, 100.0);
        assert_eq!(about(100.0, -100.0, 2.0, 1.0), 0.0);
        assert_eq!(about(0.0, 0.0, 1.0, 8.0), 0.0);
    }
}
