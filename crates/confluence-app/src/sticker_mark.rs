//! The mark of a network at the heading of a pack or a folder: how it is there,
//! in a circle as large as is needed to tell, on a button as large as a finger.

use std::cell::{Cell, RefCell};

use confluence_core::model::Protocol;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::sticker_shelf::{Look, Mark};
use crate::{motion, network};

/// The circle, and the sign of the network in it.
const CIRCLE: i32 = 28;
const GLYPH: f64 = 16.0;
const RING: f32 = 2.0;
/// What is not there is only hinted at.
const DIM: f32 = 0.45;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Face {
        pub look: Cell<Option<Look>>,
        pub network: RefCell<Option<Protocol>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Face {
        const NAME: &'static str = "ConfluenceNetworkMark";
        type Type = super::Face;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Face {}

    impl Face {
        fn glyph(&self, snapshot: &gtk::Snapshot, color: gdk::RGBA) {
            let (widget, Some(network)) = (self.obj(), *self.network.borrow()) else { return };
            let theme = gtk::IconTheme::for_display(&widget.display());
            let (scale, way) = (widget.scale_factor(), widget.direction());
            let icon = theme.lookup_icon(network::icon(network), &[], GLYPH as i32, scale, way, gtk::IconLookupFlags::FORCE_SYMBOLIC);
            let edge = ((CIRCLE as f64 - GLYPH) / 2.0) as f32;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(edge, edge));
            icon.snapshot_symbolic(snapshot, GLYPH, GLYPH, &[color; 4]);
            snapshot.restore();
        }
    }

    impl WidgetImpl for Face {
        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            (CIRCLE, CIRCLE, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (Some(look), Some(network)) = (self.look.get(), *self.network.borrow()) else { return };
            let side = CIRCLE as f32;
            let own = gdk::RGBA::parse(network::color(network)).unwrap_or(gdk::RGBA::BLACK);
            // Dark networks would be lost on a dark background.
            let text = self.obj().color();
            let drawn = network::readable(own, text);
            let whole = graphene::Rect::new(0.0, 0.0, side, side);
            let circle = gsk::RoundedRect::from_rect(whole, side / 2.0);
            let ring = |snapshot: &gtk::Snapshot| snapshot.append_border(&circle, &[RING; 4], &[drawn; 4]);
            match look {
                Look::Full => {
                    snapshot.push_rounded_clip(&circle);
                    snapshot.append_color(&own, &whole);
                    snapshot.pop();
                    self.glyph(snapshot, gdk::RGBA::WHITE);
                }
                Look::Ring => {
                    ring(snapshot);
                    self.glyph(snapshot, drawn);
                }
                Look::Half => {
                    let (left, right) =
                        (graphene::Rect::new(0.0, 0.0, side / 2.0, side), graphene::Rect::new(side / 2.0, 0.0, side / 2.0, side));
                    snapshot.push_clip(&left);
                    snapshot.push_rounded_clip(&circle);
                    snapshot.append_color(&own, &whole);
                    snapshot.pop();
                    self.glyph(snapshot, gdk::RGBA::WHITE);
                    snapshot.pop();
                    snapshot.push_clip(&right);
                    self.glyph(snapshot, drawn);
                    snapshot.pop();
                    ring(snapshot);
                }
                Look::Dim | Look::Out | Look::Refused => {
                    let dim = gdk::RGBA::new(text.red(), text.green(), text.blue(), text.alpha() * DIM);
                    self.glyph(snapshot, dim);
                    if look == Look::Out {
                        snapshot.save();
                        snapshot.translate(&graphene::Point::new(side / 2.0, side / 2.0));
                        snapshot.rotate(-45.0);
                        let line = graphene::Rect::new(1.0 - side / 2.0, -0.75, side - 2.0, 1.5);
                        snapshot.append_color(&gdk::RGBA::new(text.red(), text.green(), text.blue(), text.alpha() * 0.8), &line);
                        snapshot.restore();
                    }
                }
                Look::Busy => {}
            }
        }
    }
}

glib::wrapper! {
    pub struct Face(ObjectSubclass<imp::Face>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// One of them. What a tap does is up to who made it.
pub struct MarkButton {
    pub button: gtk::Button,
    face: Face,
    /// What lies on it: that something is being done, or that it cannot be.
    over: gtk::Overlay,
    extra: RefCell<Option<gtk::Widget>>,
}

impl MarkButton {
    pub fn new() -> MarkButton {
        let face: Face = glib::Object::new();
        let over = gtk::Overlay::new();
        over.set_child(Some(&face));
        over.set_halign(gtk::Align::Center);
        over.set_valign(gtk::Align::Center);
        let button = gtk::Button::new();
        button.set_child(Some(&over));
        for class in ["flat", "network-mark"] {
            button.add_css_class(class);
        }
        MarkButton { button, face, over, extra: RefCell::default() }
    }

    pub fn show(&self, mark: &Mark) {
        let changed = self.face.imp().look.replace(Some(mark.look)) != Some(mark.look);
        *self.face.imp().network.borrow_mut() = Some(mark.network);
        self.face.queue_draw();
        self.button.set_sensitive(mark.look != Look::Busy);
        self.button.set_tooltip_text(Some(&mark.tip));
        self.button.update_property(&[gtk::accessible::Property::Label(&mark.tip)]);
        if !changed {
            return;
        }
        if let Some(old) = self.extra.take() {
            self.over.remove_overlay(&old);
        }
        let extra = match mark.look {
            Look::Busy => motion::busy(CIRCLE - 8),
            Look::Refused => {
                let corner = gtk::Image::from_icon_name("dialog-warning-symbolic");
                corner.set_pixel_size(12);
                corner.set_halign(gtk::Align::End);
                corner.set_valign(gtk::Align::End);
                corner.add_css_class("warning");
                corner.upcast()
            }
            _ => return,
        };
        if mark.look == Look::Busy {
            extra.set_halign(gtk::Align::Center);
            extra.set_valign(gtk::Align::Center);
        }
        self.over.add_overlay(&extra);
        *self.extra.borrow_mut() = Some(extra);
    }
}
