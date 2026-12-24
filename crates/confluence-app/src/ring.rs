//! The sign of what a tap on some media does, with a ring around it that
//! fills while its file comes.

use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;

use gtk::prelude::*;

use crate::motion;
use crate::transfers::View;

/// Thickness of the ring.
const LINE: f64 = 3.0;

pub struct Ring {
    pub root: gtk::Overlay,
    icon: gtk::Image,
    arc: gtk::DrawingArea,
    /// Turns while nobody knows how much is left.
    spinner: RefCell<Option<gtk::Widget>>,
    fraction: Rc<Cell<f64>>,
    size: i32,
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
        Ring { root, icon, arc, spinner: RefCell::new(None), fraction, size }
    }

    /// Shows an icon, and around it what `view` tells of a download.
    pub fn show(&self, icon: &str, view: View) {
        if self.icon.icon_name().as_deref() != Some(icon) {
            let first = self.icon.icon_name().is_none();
            self.icon.set_icon_name(Some(icon));
            if !first && self.icon.is_mapped() {
                motion::fade(&self.icon);
            }
        }
        let known = view.percent();
        // Without movement a spinner says nothing: the empty ring stands.
        let turns = view.is_coming() && known.is_none() && motion::is_on();
        if let Some(percent) = known {
            self.fraction.set(percent as f64 / 100.0);
            self.arc.queue_draw();
        } else {
            self.fraction.set(0.0);
        }
        self.arc.set_visible(view.is_coming() && !turns);
        let turning = self.spinner.borrow().is_some();
        if turns && !turning {
            let spinner = motion::busy(self.size);
            spinner.set_can_target(false);
            self.root.add_overlay(&spinner);
            *self.spinner.borrow_mut() = Some(spinner);
        } else if !turns && let Some(spinner) = self.spinner.borrow_mut().take() {
            self.root.remove_overlay(&spinner);
        }
    }
}
