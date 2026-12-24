//! Two containers for the conversation, which must never be wider than the
//! window: a box of a size of its own that gives way where there is less
//! room, and a row that goes on in a second line.

use std::cell::Cell;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// Style class of a `Fit`, to find them all when the window changes between
/// phone and desktop.
pub const FIT: &str = "fit";

thread_local! {
    /// Whether the window has room for the list and the conversation side by
    /// side: pictures are larger then.
    static WIDE: Cell<bool> = const { Cell::new(true) };
}

pub fn is_wide() -> bool {
    WIDE.with(Cell::get)
}

pub fn set_wide(wide: bool) {
    WIDE.with(|w| w.set(wide));
}

/// Widths a picture or a video takes in a conversation, and its height at
/// most: on a phone and on a wide window.
const NARROW_BOX: (f64, f64, f64) = (240.0, 300.0, 340.0);
const WIDE_BOX: (f64, f64, f64) = (240.0, 320.0, 400.0);
/// Least height: a button with a line of text under it has to go in.
const LEAST_HEIGHT: f64 = 96.0;
/// What stands in for a picture nobody knows the size of.
const UNKNOWN: (f64, f64) = (240.0, 180.0);

/// The place a picture of `width` by `height` takes in a conversation. It
/// keeps its proportions as long as they fit in between the limits; beyond
/// them it is cropped.
pub fn picture_box(width: u32, height: u32, wide: bool) -> (i32, i32) {
    if width == 0 || height == 0 {
        return (UNKNOWN.0 as i32, UNKNOWN.1 as i32);
    }
    let (least, most, tall) = if wide { WIDE_BOX } else { NARROW_BOX };
    let ratio = height as f64 / width as f64;
    let shown = (width as f64).clamp(least, most).min(tall / ratio).max(least);
    (shown.round() as i32, (shown * ratio).clamp(LEAST_HEIGHT, tall).round() as i32)
}

/// The size of a `Fit`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    /// `least` to `most` wide and always as high.
    Line { least: i32, most: i32, height: i32 },
    /// The place of a picture of this many pixels.
    Picture { width: u32, height: u32 },
}

impl Size {
    /// Least and natural width.
    fn width(self) -> (i32, i32) {
        match self {
            Size::Line { least, most, .. } => (least, most),
            // Little enough for the narrowest window there is.
            Size::Picture { width, height } => (120, picture_box(width, height, is_wide()).0),
        }
    }

    /// Height at a width; a negative one is any.
    fn height(self, at: i32) -> i32 {
        match self {
            Size::Line { height, .. } => height,
            Size::Picture { width, height } => {
                let (own, tall) = picture_box(width, height, is_wide());
                if at < 0 || at >= own { tall } else { (tall as f64 * at as f64 / own as f64).round() as i32 }
            }
        }
    }
}

mod imp {
    use super::*;

    pub struct Fit {
        pub size: Cell<Size>,
    }

    impl Default for Fit {
        fn default() -> Self {
            Fit { size: Cell::new(Size::Picture { width: 0, height: 0 }) }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Fit {
        const NAME: &'static str = "ConfluenceFit";
        type Type = super::Fit;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Fit {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Fit {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            // What is inside takes what it is given, but the toolkit wants
            // it to have been asked, and never for less than it needs.
            let child = self.obj().first_child();
            let needs = child.as_ref().map_or(0, |c| c.measure(gtk::Orientation::Horizontal, -1).0);
            let size = self.size.get();
            if orientation == gtk::Orientation::Horizontal {
                let (least, natural) = size.width();
                (least.max(needs), natural.max(needs), -1, -1)
            } else {
                if let Some(child) = child {
                    child.measure(orientation, if for_size < 0 { -1 } else { for_size.max(needs) });
                }
                let height = size.height(for_size);
                (height, height, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, baseline, None);
            }
        }
    }

    #[derive(Default)]
    pub struct Wrap {
        /// Between two in a line, and between two lines.
        pub gap: Cell<i32>,
        /// Whether lines end at the right edge.
        pub at_end: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Wrap {
        const NAME: &'static str = "ConfluenceWrap";
        type Type = super::Wrap;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Wrap {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl Wrap {
        fn children(&self) -> Vec<gtk::Widget> {
            let mut all = Vec::new();
            let mut next = self.obj().first_child();
            while let Some(child) = next {
                next = child.next_sibling();
                if child.should_layout() {
                    all.push(child);
                }
            }
            all
        }

        /// Each child with its natural width and height.
        fn sizes(&self) -> Vec<(gtk::Widget, i32, i32)> {
            let measured = |child: gtk::Widget| {
                let width = child.measure(gtk::Orientation::Horizontal, -1).1;
                let height = child.measure(gtk::Orientation::Vertical, width).1;
                (child, width, height)
            };
            self.children().into_iter().map(measured).collect()
        }
    }

    impl WidgetImpl for Wrap {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let sizes = self.sizes();
            let gap = self.gap.get();
            if orientation == gtk::Orientation::Horizontal {
                let least = self.children().iter().map(|c| c.measure(gtk::Orientation::Horizontal, -1).0).max().unwrap_or(0);
                let all: i32 = sizes.iter().map(|s| s.1).sum::<i32>() + gap * (sizes.len() as i32 - 1).max(0);
                return (least, all.max(least), -1, -1);
            }
            let widths: Vec<i32> = sizes.iter().map(|s| s.1).collect();
            let lines = lines(&widths, gap, if for_size < 0 { i32::MAX } else { for_size });
            let tall = |line: &std::ops::Range<usize>| sizes[line.clone()].iter().map(|s| s.2).max().unwrap_or(0);
            let height = lines.iter().map(tall).sum::<i32>() + gap * (lines.len() as i32 - 1).max(0);
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let sizes = self.sizes();
            let gap = self.gap.get();
            let widths: Vec<i32> = sizes.iter().map(|s| s.1.min(width)).collect();
            let mut y = 0;
            for line in lines(&widths, gap, width) {
                let taken = widths[line.clone()].iter().sum::<i32>() + gap * (line.len() as i32 - 1);
                let tall = sizes[line.clone()].iter().map(|s| s.2).max().unwrap_or(0);
                let mut x = if self.at_end.get() { (width - taken).max(0) } else { 0 };
                for i in line {
                    let (child, _, height) = &sizes[i];
                    let place = gtk::Allocation::new(x, y + (tall - height) / 2, widths[i], *height);
                    child.size_allocate(&place, -1);
                    x += widths[i] + gap;
                }
                y += tall + gap;
            }
        }
    }
}

/// Which children share a line, given their widths.
fn lines(widths: &[i32], gap: i32, room: i32) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let (mut from, mut taken) = (0, 0i32);
    for (i, width) in widths.iter().enumerate() {
        let with = if i == from { *width } else { taken.saturating_add(gap).saturating_add(*width) };
        if i > from && with > room {
            out.push(from..i);
            (from, taken) = (i, *width);
        } else {
            taken = with;
        }
    }
    if from < widths.len() {
        out.push(from..widths.len());
    }
    out
}

glib::wrapper! {
    /// Holds one widget at a size that does not depend on it.
    pub struct Fit(ObjectSubclass<imp::Fit>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Fit {
    pub fn new(child: &impl IsA<gtk::Widget>, size: Size) -> Fit {
        let fit: Fit = glib::Object::new();
        fit.imp().size.set(size);
        fit.add_css_class(FIT);
        child.set_parent(&fit);
        fit
    }

    pub fn set_size(&self, size: Size) {
        if self.imp().size.replace(size) != size {
            self.queue_resize();
        }
    }
}

glib::wrapper! {
    /// A row of widgets that goes on in another line where they do not fit.
    pub struct Wrap(ObjectSubclass<imp::Wrap>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Wrap {
    pub fn new(gap: i32, at_end: bool) -> Wrap {
        let wrap: Wrap = glib::Object::new();
        wrap.imp().gap.set(gap);
        wrap.imp().at_end.set(at_end);
        wrap
    }

    pub fn append(&self, child: &impl IsA<gtk::Widget>) {
        child.set_parent(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_box_keeps_aspect_within_limits() {
        // A usual photo, lying and standing, on a phone and on a desktop.
        assert_eq!(picture_box(1280, 960, false), (300, 225));
        assert_eq!(picture_box(1280, 960, true), (320, 240));
        assert_eq!(picture_box(960, 1280, false), (255, 340));
        assert_eq!(picture_box(960, 1280, true), (300, 400));
        // A small one is as wide as the least.
        assert_eq!(picture_box(120, 120, false), (240, 240));
        assert_eq!(picture_box(280, 140, false), (280, 140));
        // Too long either way: cropped at the limits.
        assert_eq!(picture_box(1000, 4000, false), (240, 340));
        assert_eq!(picture_box(1000, 4000, true), (240, 400));
        assert_eq!(picture_box(4000, 400, true), (320, 96));
        // Nobody knows the size.
        assert_eq!(picture_box(0, 0, false), (240, 180));
        assert_eq!(picture_box(100, 0, true), (240, 180));
        assert_eq!(picture_box(u32::MAX, 1, false), (300, 96));
    }

    #[test]
    fn a_picture_with_less_room_scales_down() {
        let size = Size::Picture { width: 1280, height: 960 };
        let (own, tall) = picture_box(1280, 960, is_wide());
        assert_eq!(size.height(own), tall);
        assert_eq!(size.height(-1), tall);
        // More room changes nothing.
        assert_eq!(size.height(own * 2), tall);
        assert_eq!(size.height(own / 2), tall / 2);
        assert!(size.width().0 < 200);
    }

    #[test]
    fn a_row_goes_on_in_another_line() {
        assert_eq!(lines(&[], 4, 100), []);
        assert_eq!(lines(&[30, 30, 30], 4, 98).len(), 1);
        assert_eq!(lines(&[30, 30, 30], 4, 97), [0..2, 2..3]);
        // One that does not fit anywhere has a line of its own.
        assert_eq!(lines(&[300, 30, 30], 4, 100), [0..1, 1..3]);
        assert_eq!(lines(&[30, 300, 30], 4, 100), [0..1, 1..2, 2..3]);
    }
}
