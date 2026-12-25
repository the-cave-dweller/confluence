//! The tail of a bubble, drawn outside of it at its lowest corner. It takes no
//! room of its own: what lies around the bubbles leaves enough.

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{cairo, glib};

/// How far it reaches, which is what there is between a bubble and a face, and
/// how high it is.
const WIDTH: i32 = 6;
const HEIGHT: i32 = 13;

mod imp {
    use super::*;
    use std::cell::{Cell, OnceCell};

    #[derive(Default)]
    pub struct Tailed {
        pub held: OnceCell<gtk::Widget>,
        pub tail: OnceCell<gtk::DrawingArea>,
        /// It points to the right, where the user's own are.
        pub mine: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Tailed {
        const NAME: &'static str = "ConfluenceTailed";
        type Type = super::Tailed;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Tailed {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Tailed {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            self.held.get().map_or((0, 0, -1, -1), |held| held.measure(orientation, for_size))
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(held) = self.held.get() {
                held.allocate(width, height, baseline, None);
            }
            if let Some(tail) = self.tail.get().filter(|tail| tail.should_layout()) {
                // The toolkit wants it to have been asked.
                tail.measure(gtk::Orientation::Horizontal, -1);
                tail.measure(gtk::Orientation::Vertical, WIDTH);
                let x = if self.mine.get() { width } else { -WIDTH };
                tail.size_allocate(&gtk::Allocation::new(x, height - HEIGHT, WIDTH, HEIGHT), -1);
            }
        }
    }
}

glib::wrapper! {
    /// Holds a bubble, with a tail beside it.
    pub struct Tailed(ObjectSubclass<imp::Tailed>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// Draws one that points to the left, or to the right.
fn draw(cr: &cairo::Context, mine: bool, width: f64, height: f64) {
    if mine {
        cr.translate(width, 0.0);
        cr.scale(-1.0, 1.0);
    }
    cr.move_to(width, 0.0);
    cr.curve_to(width, height * 0.55, width * 0.6, height * 0.88, 0.0, height);
    cr.line_to(width, height);
    cr.close_path();
}

impl Tailed {
    /// `sticker` is whether what is held has no bubble, but for one over a
    /// picture.
    pub fn new(held: &impl IsA<gtk::Widget>, mine: bool, sticker: bool) -> Tailed {
        let tail = gtk::DrawingArea::new();
        tail.set_content_width(WIDTH);
        tail.set_content_height(HEIGHT);
        tail.set_can_target(false);
        tail.add_css_class("tail");
        // Its colour is that of the bubble.
        tail.add_css_class(if mine { "mine" } else { "theirs" });
        if sticker {
            tail.add_css_class("sticker");
        }
        tail.set_draw_func(move |tail, cr, width, height| {
            draw(cr, mine, width.into(), height.into());
            cr.set_source_color(&tail.color());
            let _ = cr.fill();
        });
        let this: Tailed = glib::Object::new();
        held.set_parent(&this);
        tail.set_parent(&this);
        let own = this.imp();
        own.mine.set(mine);
        let _ = own.held.set(held.as_ref().clone());
        let _ = own.tail.set(tail);
        this
    }

    /// Only the last of the bubbles that belong together points at who sent
    /// them.
    pub fn show_tail(&self, shows: bool) {
        if let Some(tail) = self.imp().tail.get() {
            tail.set_visible(shows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_begins_at_its_bubble_and_points_away() {
        // How much of each column is filled.
        let columns = |mine: bool| {
            let mut surface = cairo::ImageSurface::create(cairo::Format::A8, WIDTH, HEIGHT).unwrap();
            {
                let cr = cairo::Context::new(&surface).unwrap();
                draw(&cr, mine, WIDTH.into(), HEIGHT.into());
                cr.set_source_rgb(0.0, 0.0, 0.0);
                cr.fill().unwrap();
            }
            let stride = surface.stride() as usize;
            let data = surface.data().unwrap();
            (0..WIDTH as usize).map(|x| data.chunks(stride).map(|line| u32::from(line[x])).sum::<u32>()).collect::<Vec<_>>()
        };
        let theirs = columns(false);
        assert!(theirs.is_sorted() && theirs[0] < theirs[5], "{theirs:?}");
        let mut mine = columns(true);
        mine.reverse();
        assert!(mine.iter().zip(&theirs).all(|(a, b)| a.abs_diff(*b) < 40), "{mine:?} {theirs:?}");
    }
}
