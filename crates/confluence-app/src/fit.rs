//! Containers for the conversation, which must never be wider than the window:
//! a box of a size of its own that gives way where there is less room, a row
//! that goes on in a second line, a text with something at its end, and the
//! pictures of an album.

use std::cell::{Cell, OnceCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, pango};

use crate::album;

/// Style class of what has another size on a phone than on the desktop, to
/// find it all when the window changes between the two.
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
/// Width of the pictures of an album, on a phone and on a wide window, and the
/// least they go down to.
const ALBUM: (i32, i32) = (260, 320);
const ALBUM_LEAST: i32 = 150;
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

fn album_width() -> i32 {
    if is_wide() { ALBUM.1 } else { ALBUM.0 }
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
                // At no width in particular the least is that of the narrowest.
                let least = if for_size < 0 { size.height(size.width().0.max(needs)) } else { height };
                (least, height, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, baseline, None);
            }
        }
    }

    #[derive(Default)]
    pub struct Snug;

    #[glib::object_subclass]
    impl ObjectSubclass for Snug {
        const NAME: &'static str = "ConfluenceSnug";
        type Type = super::Snug;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Snug {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Snug {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else { return (0, 0, -1, -1) };
            let (least, own, ..) = child.measure(gtk::Orientation::Horizontal, -1);
            if orientation == gtk::Orientation::Horizontal {
                return (least, own, -1, -1);
            }
            let (low, high, ..) = child.measure(orientation, super::snug(least, own, for_size));
            // At no width in particular the least is that of any: a picture with
            // less room is lower.
            let low = if for_size < 0 { low.min(child.measure(orientation, -1).0) } else { low };
            (low, high, -1, -1)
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
        pub lines: Cell<i32>,
        pub lies: Cell<Lies>,
        /// The width it asks for at most, unless it is 0.
        pub most: Cell<i32>,
        /// The first one makes room for the others.
        pub yields: Cell<bool>,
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

        /// Each child with its width, the natural one where there is `room`
        /// for that, and its height then.
        fn sizes(&self, room: i32) -> Vec<(gtk::Widget, i32, i32)> {
            let children = self.children();
            let needs: Vec<_> = children.iter().map(|child| child.measure(gtk::Orientation::Horizontal, -1)).collect();
            let mut widths: Vec<i32> = needs.iter().map(|(least, natural, ..)| (*natural).min(room).max(*least)).collect();
            if self.yields.get() && !widths.is_empty() {
                widths[0] = super::first_width(&widths, needs[0].0, self.gap.get(), room);
            }
            let measured = |(child, width): (gtk::Widget, i32)| {
                let height = child.measure(gtk::Orientation::Vertical, width).1;
                (child, width, height)
            };
            children.into_iter().zip(widths).map(measured).collect()
        }
    }

    impl WidgetImpl for Wrap {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let room = if for_size < 0 || orientation == gtk::Orientation::Horizontal { i32::MAX } else { for_size };
            let sizes = self.sizes(room);
            let gap = self.gap.get();
            if orientation == gtk::Orientation::Horizontal && self.lies.get() == Lies::InOneLine {
                return (0, sizes.iter().map(|s| s.1).sum::<i32>() + gap * (sizes.len() as i32 - 1).max(0), -1, -1);
            }
            if orientation == gtk::Orientation::Horizontal {
                let least = self.children().iter().map(|c| c.measure(gtk::Orientation::Horizontal, -1).0).max().unwrap_or(0);
                let all: i32 = sizes.iter().map(|s| s.1).sum::<i32>() + gap * (sizes.len() as i32 - 1).max(0);
                let most = if self.most.get() > 0 { self.most.get() } else { i32::MAX };
                return (least, all.min(most).max(least), -1, -1);
            }
            let widths: Vec<i32> = sizes.iter().map(|s| s.1).collect();
            let mut lines = lines(&widths, gap, room);
            if self.lies.get() == Lies::InOneLine {
                lines.truncate(1);
            }
            let tall = |line: &std::ops::Range<usize>| sizes[line.clone()].iter().map(|s| s.2).max().unwrap_or(0);
            let height = lines.iter().map(tall).sum::<i32>() + self.lines.get() * (lines.len() as i32 - 1).max(0);
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let sizes = self.sizes(width);
            let gap = self.gap.get();
            let widths: Vec<i32> = sizes.iter().map(|s| s.1).collect();
            let mut y = 0;
            let mut lines = lines(&widths, gap, width);
            if self.lies.get() == Lies::InOneLine {
                let fit = that_fit(&widths, gap, width);
                for (i, (child, ..)) in sizes.iter().enumerate() {
                    child.set_child_visible(i < fit);
                }
                lines.truncate(usize::from(fit > 0));
            }
            for line in lines {
                let taken = widths[line.clone()].iter().sum::<i32>() + gap * (line.len() as i32 - 1);
                let tall = sizes[line.clone()].iter().map(|s| s.2).max().unwrap_or(0);
                let spare = (width - taken).max(0);
                let mut x = if self.lies.get() == Lies::AtEnd { spare } else { 0 };
                for i in line {
                    let (child, _, height) = &sizes[i];
                    if self.lies.get() == Lies::Apart && i > 0 && i + 1 == sizes.len() {
                        x += spare;
                    }
                    let place = gtk::Allocation::new(x, y + (tall - height) / 2, widths[i], *height);
                    child.size_allocate(&place, -1);
                    x += widths[i] + gap;
                }
                y += tall + self.lines.get();
            }
        }
    }

    #[derive(Default)]
    pub struct Ended {
        pub text: OnceCell<gtk::Label>,
        pub end: OnceCell<gtk::Widget>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Ended {
        const NAME: &'static str = "ConfluenceEnded";
        type Type = super::Ended;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Ended {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    /// The two of them at some width.
    struct Lying {
        text: i32,
        /// Width and height of what stands at the end.
        end: (i32, i32),
        /// It has room in the last line of the text.
        inside: bool,
    }

    impl Ended {
        /// What stands at the end, unless it is hidden.
        fn end(&self) -> Option<&gtk::Widget> {
            self.end.get().filter(|end| end.should_layout())
        }

        fn lie(&self, text: &gtk::Label, end: &gtk::Widget, width: i32) -> Lying {
            let needs = text.measure(gtk::Orientation::Horizontal, -1).0;
            let height = text.measure(gtk::Orientation::Vertical, width.max(needs)).1;
            let (least, own, ..) = end.measure(gtk::Orientation::Horizontal, -1);
            let wide = own.min(width).max(least);
            let high = end.measure(gtk::Orientation::Vertical, wide).1;
            let inside = super::last_line(text, width).1 + super::BEFORE_END + own <= width;
            Lying { text: height, end: (wide, high), inside }
        }
    }

    impl WidgetImpl for Ended {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(text) = self.text.get() else { return (0, 0, -1, -1) };
            let Some(end) = self.end() else {
                let (least, own, ..) = text.measure(orientation, for_size);
                return (least, own, -1, -1);
            };
            let (needs, own, ..) = text.measure(gtk::Orientation::Horizontal, -1);
            let (least, wide, ..) = end.measure(gtk::Orientation::Horizontal, -1);
            // One line is as wide as both. More of them stay as they are, and
            // have room at the end of the last one or not.
            let (lines, last) = super::last_line(text, own);
            let natural = own.max(wide).max(if lines == 1 { last + super::BEFORE_END + wide } else { 0 });
            if orientation == gtk::Orientation::Horizontal {
                return (needs.max(least), natural, -1, -1);
            }
            let lying = self.lie(text, end, if for_size < 0 { natural } else { for_size });
            let height = if lying.inside { lying.text.max(lying.end.1) } else { lying.text + lying.end.1 };
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(text) = self.text.get() else { return };
            let Some(end) = self.end() else { return text.allocate(width, height, -1, None) };
            let lying = self.lie(text, end, width);
            text.size_allocate(&gtk::Allocation::new(0, 0, width, lying.text.max(if lying.inside { height } else { 0 })), -1);
            let (wide, high) = lying.end;
            end.size_allocate(&gtk::Allocation::new(width - wide, height - high, wide, high), -1);
        }
    }

    #[derive(Default)]
    pub struct Mosaic {
        /// How many pictures the album has. Not all of them may be in here.
        pub of: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Mosaic {
        const NAME: &'static str = "ConfluenceMosaic";
        type Type = super::Mosaic;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Mosaic {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl Mosaic {
        /// Each picture with its place, when there is this much room.
        fn places(&self, width: i32) -> Vec<(gtk::Widget, album::Cell)> {
            let children = std::iter::successors(self.obj().first_child(), |child| child.next_sibling());
            children.zip(album::layout(self.of.get(), width, album_width())).collect()
        }
    }

    impl WidgetImpl for Mosaic {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let wanted = album_width();
            if orientation == gtk::Orientation::Horizontal {
                // The pictures take what they are given, but want to be asked.
                for (child, _) in self.places(wanted) {
                    child.measure(orientation, -1);
                }
                return (ALBUM_LEAST, wanted, -1, -1);
            }
            let height = |width: i32| {
                let places = self.places(width);
                for (child, cell) in &places {
                    child.measure(orientation, cell.w);
                }
                album::height(&places.into_iter().map(|(_, cell)| cell).collect::<Vec<_>>())
            };
            let own = height(if for_size < 0 { wanted } else { for_size.max(ALBUM_LEAST) });
            // At no width in particular the least is that of the narrowest.
            let least = if for_size < 0 { height(ALBUM_LEAST) } else { own };
            (least, own, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            for (child, cell) in self.places(width) {
                child.size_allocate(&gtk::Allocation::new(cell.x, cell.y, cell.w, cell.h), -1);
            }
        }
    }
}

/// How the widgets of a `Wrap` lie in its lines.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Lies {
    /// Each line begins at the left edge.
    #[default]
    AtStart,
    /// Each line ends at the right one.
    AtEnd,
    /// They begin at the left, and the last widget of all is at the right.
    Apart,
    /// There is one line, from the left edge. What it has no room for is not
    /// shown.
    InOneLine,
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

/// The width of the first of these when it makes room for the others beside it.
/// It keeps its own where they do not fit even next to the `least` of it.
fn first_width(widths: &[i32], least: i32, gap: i32, room: i32) -> i32 {
    let left = widths[1..].iter().fold(room, |left, width| left.saturating_sub(*width).saturating_sub(gap));
    if left < least { widths[0] } else { widths[0].min(left) }
}

/// Room between a text and what stands at the end of its last line.
const BEFORE_END: i32 = 8;

/// How many lines a text has at a width, and where the last one ends.
fn last_line(text: &gtk::Label, width: i32) -> (i32, i32) {
    // The label's own is for the width that it has now.
    let layout = text.layout().copy();
    layout.set_width(width.saturating_mul(pango::SCALE));
    let mut line = layout.iter();
    while line.next_line() {}
    let (_, place) = line.line_extents();
    let end = place.x() + place.width();
    (layout.line_count(), (end + pango::SCALE - 1) / pango::SCALE)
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

/// The width that something gets where there is so much room, when it takes no
/// more than its own. Negative room is any.
fn snug(least: i32, own: i32, room: i32) -> i32 {
    if room < 0 { own } else { room.clamp(least, own.max(least)) }
}

glib::wrapper! {
    /// Holds one widget that never gets more than its own width, and is as high
    /// as it is at that one. A box takes the height it would have with all the
    /// room there is, where a text needs fewer lines.
    pub struct Snug(ObjectSubclass<imp::Snug>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Snug {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Snug {
        let snug: Snug = glib::Object::new();
        child.set_parent(&snug);
        snug
    }
}

glib::wrapper! {
    /// A text with something small after it: in its last line where that has
    /// room left, and beneath it where not.
    pub struct Ended(ObjectSubclass<imp::Ended>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Ended {
    pub fn new(text: &gtk::Label, end: &impl IsA<gtk::Widget>) -> Ended {
        let ended: Ended = glib::Object::new();
        text.set_parent(&ended);
        end.set_parent(&ended);
        let _ = ended.imp().text.set(text.clone());
        let _ = ended.imp().end.set(end.as_ref().clone());
        ended
    }
}

glib::wrapper! {
    /// A row of widgets that goes on in another line where they do not fit.
    pub struct Wrap(ObjectSubclass<imp::Wrap>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Wrap {
    pub fn new(gap: i32, lies: Lies) -> Wrap {
        Wrap::with_lines(gap, gap, lies)
    }

    /// One with other room between its lines than in them.
    pub fn with_lines(gap: i32, lines: i32, lies: Lies) -> Wrap {
        let wrap: Wrap = glib::Object::new();
        wrap.imp().gap.set(gap);
        wrap.imp().lines.set(lines);
        wrap.imp().lies.set(lies);
        wrap
    }

    /// Has it ask for no more than this, and go on in another line then.
    pub fn ask_at_most(&self, width: i32) {
        self.imp().most.set(width);
        self.queue_resize();
    }

    /// Has the first one become narrower, as far as it can, before the others go
    /// on in another line.
    pub fn first_yields(&self) {
        self.imp().yields.set(true);
        self.queue_resize();
    }

    pub fn append(&self, child: &impl IsA<gtk::Widget>) {
        child.set_parent(self);
    }
}

glib::wrapper! {
    /// The pictures of an album, each in the place `album::layout` gives it.
    pub struct Mosaic(ObjectSubclass<imp::Mosaic>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Mosaic {
    /// For an album of this many pictures. Those without a place of their own
    /// stay out.
    pub fn new(of: usize) -> Mosaic {
        let mosaic: Mosaic = glib::Object::new();
        mosaic.imp().of.set(of);
        mosaic.add_css_class(FIT);
        mosaic
    }

    pub fn append(&self, child: &impl IsA<gtk::Widget>) {
        child.set_parent(self);
    }
}

/// How many children go in the first line, given their widths. None if not
/// even the first one does.
fn that_fit(widths: &[i32], gap: i32, width: i32) -> usize {
    let first = lines(widths, gap, width).first().map_or(0, |line| line.end);
    if first == 1 && widths[0] > width { 0 } else { first }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_holds_what_fits_in_it() {
        assert_eq!(that_fit(&[26, 42], 4, 73), 2);
        assert_eq!(that_fit(&[26, 48], 4, 73), 1);
        assert_eq!(that_fit(&[90], 4, 73), 0);
        assert_eq!(that_fit(&[90, 10], 4, 73), 0);
        assert_eq!(that_fit(&[], 4, 73), 0);
    }

    #[test]
    fn nothing_is_measured_wider_than_it_gets() {
        assert_eq!([-1, 100, 200, 560].map(|room| snug(120, 328, room)), [328, 120, 200, 328]);
        // One that says less than it needs.
        assert_eq!(snug(120, 0, 560), 120);
    }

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
    fn the_first_of_a_row_makes_room_for_the_others() {
        // All of them fit as they are.
        assert_eq!(first_width(&[210, 120], 160, 8, 350), 210);
        assert_eq!(first_width(&[210, 120], 160, 8, i32::MAX), 210);
        assert_eq!(first_width(&[210], 160, 8, 350), 210);
        // Only next to a narrower one, down to the least of it.
        assert_eq!(first_width(&[210, 120], 160, 8, 310), 182);
        assert_eq!(first_width(&[210, 120], 160, 8, 288), 160);
        assert_eq!(first_width(&[210, 60, 60], 160, 8, 310), 174);
        // Not even so: they are in another line, and it needs not give way.
        assert_eq!(first_width(&[210, 120], 160, 8, 287), 210);
        assert_eq!(lines(&[210, 120], 8, 287), [0..1, 1..2]);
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
