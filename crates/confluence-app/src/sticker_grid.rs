//! A grid of squares that takes the height of all of them, and holds widgets
//! only for those that are looked at: a library has thousands of stickers.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ops::Range;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, gsk};

/// How many squares go in a line of this width: as many as fit without being
/// narrower than `side`.
fn columns(width: i32, side: i32) -> usize {
    (width / side.max(1)).max(1) as usize
}

fn lines(count: usize, columns: usize) -> i32 {
    count.div_ceil(columns) as i32
}

/// The squares in the lines that `top` to `bottom` touch.
fn between(top: f64, bottom: f64, side: i32, columns: usize, count: usize) -> Range<usize> {
    if bottom <= top {
        return 0..0;
    }
    let line = |y: f64| (y.max(0.0) / side as f64) as usize;
    let last = (line(bottom) + 1).saturating_mul(columns).min(count);
    let first = line(top).saturating_mul(columns).min(last);
    if bottom < 0.0 { 0..0 } else { first..last }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Grid {
        pub side: Cell<i32>,
        pub count: Cell<usize>,
        pub children: RefCell<BTreeMap<usize, gtk::Widget>>,
        /// Told once it has a place and a size.
        pub laid: RefCell<Option<Box<dyn Fn()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Grid {
        const NAME: &'static str = "ConfluenceStickerGrid";
        type Type = super::Grid;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Grid {
        fn dispose(&self) {
            for child in self.children.take().into_values() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Grid {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (side, count) = (self.side.get(), self.count.get());
            if orientation == gtk::Orientation::Horizontal {
                return (side, side * 4, -1, -1);
            }
            if for_size < 0 {
                return (lines(count.min(1), 1) * side, lines(count, 4) * side, -1, -1);
            }
            let height = lines(count, columns(for_size, side)) * side;
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let children = self.children.borrow().clone();
            for (at, child) in children {
                let (x, y, wide, tall) = super::place(at, width, self.side.get());
                // The toolkit wants it to have been asked, and never for less
                // than it needs.
                let least = child.measure(gtk::Orientation::Horizontal, -1).0;
                child.measure(gtk::Orientation::Vertical, wide.max(least));
                let to = gsk::Transform::new().translate(&graphene::Point::new(x as f32, y as f32));
                child.allocate(wide.max(least), tall, -1, Some(to));
            }
            if let Some(laid) = self.laid.borrow().as_ref() {
                laid();
            }
        }
    }
}

/// Where a square is: from the left and from the top, its width and its height.
fn place(at: usize, width: i32, side: i32) -> (i32, i32, i32, i32) {
    let columns = columns(width, side);
    let (line, column) = ((at / columns) as i32, (at % columns) as i32);
    // What is left over is shared out, down to the last pixel.
    let edge = |column: i32| (width as i64 * column as i64 / columns as i64) as i32;
    (edge(column), line * side, edge(column + 1) - edge(column), side)
}

glib::wrapper! {
    pub struct Grid(ObjectSubclass<imp::Grid>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Grid {
    /// `side` is the height of a square, and the least width of it. `laid` is
    /// told whenever the grid was laid out, when nothing may be added to it.
    pub fn new(side: i32, laid: impl Fn() + 'static) -> Grid {
        let grid: Grid = glib::Object::new();
        grid.imp().side.set(side);
        *grid.imp().laid.borrow_mut() = Some(Box::new(laid));
        grid
    }

    pub fn set_side(&self, side: i32) {
        if self.imp().side.replace(side) != side {
            self.queue_resize();
        }
    }

    /// How many squares there are. Those with a widget keep it.
    pub fn set_count(&self, count: usize) {
        if self.imp().count.replace(count) != count {
            self.queue_resize();
        }
    }

    /// The squares that `top` to `bottom`, from its own top, show.
    pub fn between(&self, top: f64, bottom: f64) -> Range<usize> {
        let (side, count) = (self.imp().side.get(), self.imp().count.get());
        between(top, bottom, side, columns(self.width(), side), count)
    }

    /// Where these squares begin and end, from its own top.
    pub fn span(&self, squares: &Range<usize>) -> (f64, f64) {
        let side = self.imp().side.get();
        let columns = columns(self.width(), side);
        ((squares.start / columns) as f64 * side as f64, lines(squares.end, columns) as f64 * side as f64)
    }

    pub fn holds(&self, at: usize) -> bool {
        self.imp().children.borrow().contains_key(&at)
    }

    pub fn child(&self, at: usize) -> Option<gtk::Widget> {
        self.imp().children.borrow().get(&at).cloned()
    }

    /// Has a widget in a square, in place of the one it had.
    pub fn put(&self, at: usize, child: &gtk::Widget) {
        self.take(at);
        // Those before it come before it for the keyboard too.
        let next = self.imp().children.borrow().range(at..).next().map(|(_, next)| next.clone());
        child.insert_before(self, next.as_ref());
        self.imp().children.borrow_mut().insert(at, child.clone());
    }

    pub fn take(&self, at: usize) {
        let child = self.imp().children.borrow_mut().remove(&at);
        if let Some(child) = child {
            child.unparent();
        }
    }

    /// The squares that have a widget.
    pub fn held(&self) -> Vec<usize> {
        self.imp().children.borrow().keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_go_in_a_line_on_the_narrowest_phone() {
        assert_eq!(columns(338, 84), 4);
        assert_eq!(columns(388, 84), 4);
        assert_eq!(columns(330, 96), 3);
        assert_eq!(columns(40, 84), 1);
        assert_eq!([lines(0, 4), lines(1, 4), lines(4, 4), lines(5, 4)], [0, 1, 1, 2]);
        // They fill the line, without a gap.
        let line: Vec<_> = (0..4).map(|at| place(at, 339, 84)).collect();
        assert_eq!(line[0].0, 0);
        assert!(line.windows(2).all(|two| two[0].0 + two[0].2 == two[1].0));
        assert_eq!(line[3].0 + line[3].2, 339);
        assert_eq!(place(5, 339, 84).1, 84);
    }

    #[test]
    fn only_the_lines_in_sight_are_held() {
        let seen = |top: f64, bottom: f64| between(top, bottom, 50, 4, 30);
        assert_eq!(seen(0.0, 100.0), 0..12);
        assert_eq!(seen(-80.0, 40.0), 0..4);
        assert_eq!(seen(120.0, 130.0), 8..12);
        // The end is not over a whole line, and beyond it there is nothing.
        assert_eq!(seen(340.0, 900.0), 24..30);
        assert!(seen(500.0, 900.0).is_empty());
        assert!(seen(-300.0, -100.0).is_empty());
        assert!(seen(10.0, 10.0).is_empty());
    }
}
