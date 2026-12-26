//! The sign of what a tap on some media does, with a ring around it that
//! fills while its file comes.

use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use crate::motion;
use crate::transfers::View;

/// Thickness of the ring.
const LINE: f64 = 3.0;
/// A file that comes sooner than this has no ring, which would only flash.
const LATE: Duration = Duration::from_millis(150);

pub struct Ring {
    pub root: gtk::Overlay,
    icon: gtk::Image,
    around: Rc<Around>,
}

/// What is around the icon while a file comes.
struct Around {
    root: gtk::Overlay,
    arc: gtk::DrawingArea,
    /// Turns while nobody knows how much is left.
    spinner: RefCell<Option<gtk::Widget>>,
    fraction: Rc<Cell<f64>>,
    /// Takes the arc to where it is to be.
    grows: RefCell<Option<adw::Animation>>,
    size: i32,
    view: Cell<View>,
    /// It is not there yet, and will be.
    due: Cell<bool>,
}

impl Ring {
    /// `size` is the side of the whole, `glyph` that of the icon in it.
    pub fn new(size: i32, glyph: i32) -> Ring {
        let icon = gtk::Image::new();
        icon.set_pixel_size(glyph);
        icon.set_size_request(size, size);
        let fraction = Rc::new(Cell::new(0.0));
        let arc = gtk::DrawingArea::new();
        arc.add_css_class("media-ring");
        arc.set_can_target(false);
        arc.set_visible(false);
        let shown = fraction.clone();
        arc.set_draw_func(move |area, cr, width, height| {
            let color = area.color();
            let (x, y) = (width as f64 / 2.0, height as f64 / 2.0);
            let radius = x.min(y) - LINE / 2.0;
            let (red, green, blue) = (color.red() as f64, color.green() as f64, color.blue() as f64);
            cr.set_line_width(LINE);
            cr.set_source_rgba(red, green, blue, 0.25);
            cr.arc(x, y, radius, 0.0, TAU);
            let _ = cr.stroke();
            if shown.get() > 0.0 {
                cr.set_line_cap(gtk::cairo::LineCap::Round);
                cr.set_source_rgba(red, green, blue, 1.0);
                cr.arc(x, y, radius, -FRAC_PI_2, TAU * shown.get() - FRAC_PI_2);
                let _ = cr.stroke();
            }
        });
        let root = gtk::Overlay::new();
        root.set_child(Some(&icon));
        root.add_overlay(&arc);
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::Center);
        let around = Around {
            root: root.clone(),
            arc,
            spinner: RefCell::new(None),
            fraction,
            grows: RefCell::new(None),
            size,
            view: Cell::new(View::NotHere),
            due: Cell::new(false),
        };
        Ring { root, icon, around: Rc::new(around) }
    }

    /// Shows an icon, and around it what `view` tells of a download.
    pub fn show(&self, icon: &str, view: View) {
        let first = self.icon.icon_name().is_none();
        if self.icon.icon_name().as_deref() != Some(icon) {
            self.icon.set_icon_name(Some(icon));
            if !first && self.icon.is_mapped() {
                motion::turn(&self.icon);
            }
        }
        self.around.view.set(view);
        // One that was coming before this was built is not new.
        if view.is_coming() && !first && !self.around.is_there() { self.around.comes() } else { self.around.dress() }
    }
}

impl Around {
    fn is_there(&self) -> bool {
        self.arc.get_visible()
    }

    fn comes(self: &Rc<Self>) {
        if self.due.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(LATE, move || {
            if let Some(this) = weak.upgrade() {
                this.due.set(false);
                this.dress();
            }
        });
    }

    fn dress(self: &Rc<Self>) {
        let (view, stood) = (self.view.get(), self.arc.get_visible());
        let known = view.percent();
        // Without movement a spinner says nothing, and in its first half second
        // it draws nothing: the empty ring is there from the start.
        let turns = view.is_coming() && known.is_none() && motion::is_on();
        self.arc.set_visible(view.is_coming());
        self.goes_to(known.map_or(0.0, |percent| f64::from(percent) / 100.0), stood);
        let turning = self.spinner.borrow().is_some();
        if turns && !turning {
            let spinner = motion::busy(self.size);
            spinner.set_can_target(false);
            let weak = Rc::downgrade(self);
            motion::follow(&spinner, move |_| {
                if let Some(this) = weak.upgrade() {
                    this.dress();
                }
            });
            self.root.add_overlay(&spinner);
            *self.spinner.borrow_mut() = Some(spinner);
        } else if !turns && let Some(spinner) = self.spinner.take() {
            self.root.remove_overlay(&spinner);
        }
    }

    /// Has the arc be so long; `slowly`, when it was there and has got longer.
    fn goes_to(&self, to: f64, slowly: bool) {
        if let Some(before) = self.grows.take() {
            before.pause();
        }
        let from = self.fraction.get();
        if !slowly || to <= from {
            self.fraction.set(to);
            return self.arc.queue_draw();
        }
        let (fraction, arc) = (self.fraction.clone(), self.arc.downgrade());
        let step = move |at| {
            fraction.set(at);
            if let Some(arc) = arc.upgrade() {
                arc.queue_draw();
            }
        };
        self.grows.replace(Some(motion::between(&self.arc, from, to, motion::NORMAL, step)));
    }
}
