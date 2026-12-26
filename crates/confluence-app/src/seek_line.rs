//! The position in something that plays, and the finger that changes it: the
//! bars of a voice message, or a line with a knob for everything else.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use gtk::glib;

use crate::motion::{self, Playhead};

/// Width of a bar and the room to the next one.
const BAR: f64 = 3.0;
const GAP: f64 = 2.0;
/// Height of the lowest and of the highest bar.
const BAR_LOW: f64 = 4.0;
const BAR_HIGH: f64 = 26.0;
/// How strong what was not played yet is drawn.
const REST: f64 = 0.35;
const KNOB: f64 = 6.0;
/// How much larger the knob is under a finger, and the room it needs for that
/// at the ends of the line.
const HELD: f64 = 1.3;
const INSET: f64 = KNOB * HELD;
/// Movement after which a finger drags and no longer taps.
const SLOP: f64 = 8.0;

pub enum Shape {
    /// Loudness of the sound along its length, 0 to 100.
    Bars(Vec<u8>),
    Line,
}

/// What the finger does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Touch {
    Drags,
    /// The end of a tap or of a drag.
    Lets,
}

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    None,
    Down,
    Dragging,
    /// The finger scrolls the list, or the menu came up.
    Lost,
}

type OnSeek = RefCell<Option<Box<dyn Fn(f64, Touch)>>>;

pub struct SeekLine {
    pub area: gtk::DrawingArea,
    fraction: Rc<Cell<f64>>,
    /// What plays, and whether something looks at it between its reports.
    head: Rc<Cell<Option<Playhead>>>,
    looks: Rc<Cell<bool>>,
    /// Whether the position can be changed.
    active: Rc<Cell<bool>>,
    hold: Rc<Cell<Hold>>,
    on_seek: Rc<OnSeek>,
}

/// How many bars go in a width.
fn bar_count(width: f64) -> usize {
    ((width + GAP) / (BAR + GAP)).floor().max(1.0) as usize
}

/// Reduces samples to `count` bars, each as high as the loudest it covers.
fn bars(samples: &[u8], count: usize) -> Vec<u8> {
    if samples.is_empty() {
        return Vec::new();
    }
    (0..count)
        .map(|i| {
            let from = (i * samples.len() / count).min(samples.len() - 1);
            let to = ((i + 1) * samples.len()).div_ceil(count).clamp(from + 1, samples.len());
            samples[from..to].iter().copied().max().unwrap_or(0)
        })
        .collect()
}

/// Stands in for the bars of a message that came without them: gentle hills
/// that are always the same for the same message.
pub fn pattern(id: &str) -> Vec<u8> {
    let mut seed = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    let phase = |bits: u64| (bits & 0xff) as f64 / 255.0 * std::f64::consts::TAU;
    let (slow, quick) = (phase(seed >> 8), phase(seed >> 24));
    (0..64)
        .map(|i| {
            // A xorshift step per bar roughens the hills a little.
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let rough = (seed % 17) as f64 - 8.0;
            let hills = 16.0 * (i as f64 * 0.21 + slow).sin() + 9.0 * (i as f64 * 0.67 + quick).sin();
            (42.0 + hills + rough).clamp(10.0, 80.0) as u8
        })
        .collect()
}

/// How much of bar `i` of `count` was played, 0 to 1.
fn played(i: usize, count: usize, fraction: f64) -> f64 {
    (fraction * count as f64 - i as f64).clamp(0.0, 1.0)
}

fn draw_bars(cr: &gtk::cairo::Context, color: gtk::gdk::RGBA, samples: &[u8], fraction: f64, width: f64, height: f64) {
    let count = bar_count(width);
    cr.set_line_width(BAR);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    for (i, value) in bars(samples, count).into_iter().enumerate() {
        let alpha = REST + (1.0 - REST) * played(i, count, fraction);
        cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, alpha);
        let tall = (BAR_LOW + (BAR_HIGH - BAR_LOW) * value as f64 / 100.0).min(height);
        let x = i as f64 * (BAR + GAP) + BAR / 2.0;
        // The round ends add their own half of the width.
        let half = (tall - BAR).max(0.0) / 2.0;
        cr.move_to(x, height / 2.0 - half);
        cr.line_to(x, height / 2.0 + half);
        let _ = cr.stroke();
    }
}

/// `knob` is how large its knob is, when it has one.
fn draw_line(cr: &gtk::cairo::Context, color: gtk::gdk::RGBA, fraction: f64, knob: Option<f64>, width: f64, height: f64) {
    let y = height / 2.0;
    let (from, to) = (INSET, (width - INSET).max(INSET));
    let at = from + (to - from) * fraction;
    let paint = |alpha| cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, alpha);
    cr.set_line_width(BAR);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    paint(REST);
    cr.move_to(from, y);
    cr.line_to(to, y);
    let _ = cr.stroke();
    paint(1.0);
    if fraction > 0.0 {
        cr.move_to(from, y);
        cr.line_to(at, y);
        let _ = cr.stroke();
    }
    if let Some(knob) = knob {
        cr.arc(at, y, KNOB * knob, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
}

impl SeekLine {
    pub fn new(shape: Shape) -> SeekLine {
        let area = gtk::DrawingArea::new();
        area.add_css_class("voice-wave");
        let fraction = Rc::new(Cell::new(0.0));
        let active = Rc::new(Cell::new(false));
        let hold = Rc::new(Cell::new(Hold::None));
        let on_seek: Rc<OnSeek> = Rc::default();
        let (shown, can) = (fraction.clone(), active.clone());
        // The knob is a point and not a stretch: its middle goes from end to
        // end of the line.
        let has_knob = matches!(shape, Shape::Line);
        let inset = if has_knob { INSET } else { 0.0 };
        let knob = Rc::new(Cell::new(1.0));
        let size = knob.clone();
        area.set_draw_func(move |area, cr, width, height| match &shape {
            Shape::Bars(samples) => draw_bars(cr, area.color(), samples, shown.get(), width as f64, height as f64),
            Shape::Line => draw_line(cr, area.color(), shown.get(), can.get().then(|| size.get()), width as f64, height as f64),
        });
        let grow = {
            let (area, under_way) = (area.downgrade(), RefCell::new(None::<adw::Animation>));
            Rc::new(move |to: f64| {
                let Some(area) = area.upgrade().filter(|_| has_knob && knob.get() != to) else { return };
                if let Some(before) = under_way.take() {
                    before.pause();
                }
                let (knob, weak) = (knob.clone(), area.downgrade());
                let from = knob.get();
                let step = move |size| {
                    knob.set(size);
                    if let Some(area) = weak.upgrade() {
                        area.queue_draw();
                    }
                };
                under_way.replace(Some(motion::between(&area, from, to, motion::QUICK, step)));
            })
        };

        let drag = gtk::GestureDrag::new();
        let start = Rc::new(Cell::new(0.0));
        let began = start.clone();
        let place = move |g: &gtk::GestureDrag, moved: f64| {
            let width = g.widget()?.width() as f64 - 2.0 * inset;
            (width > 0.0).then(|| ((began.get() + moved - inset) / width).clamp(0.0, 1.0))
        };
        {
            let (hold, active, grow) = (hold.clone(), active.clone(), grow.clone());
            drag.connect_drag_begin(move |_, x, _| {
                start.set(x);
                hold.set(if active.get() { Hold::Down } else { Hold::Lost });
                if active.get() && motion::is_on() {
                    grow(HELD);
                }
            });
        }
        {
            let (hold, fraction, on_seek, place) = (hold.clone(), fraction.clone(), on_seek.clone(), place.clone());
            drag.connect_drag_update(move |g, x, y| {
                if hold.get() == Hold::Down && x.hypot(y) > SLOP {
                    let sideways = x.abs() > y.abs();
                    hold.set(if sideways { Hold::Dragging } else { Hold::Lost });
                    g.set_state(if sideways { gtk::EventSequenceState::Claimed } else { gtk::EventSequenceState::Denied });
                }
                if hold.get() == Hold::Dragging
                    && let Some(at) = place(g, x)
                {
                    fraction.set(at);
                    if let Some(area) = g.widget() {
                        area.queue_draw();
                    }
                    if let Some(f) = on_seek.borrow().as_ref() {
                        f(at, Touch::Drags);
                    }
                }
            });
        }
        {
            let hold = hold.clone();
            // The end is told after this too.
            drag.connect_cancel(move |_, _| {
                if hold.get() == Hold::Down {
                    hold.set(Hold::Lost);
                }
            });
        }
        {
            let (hold, on_seek) = (hold.clone(), on_seek.clone());
            drag.connect_drag_end(move |g, x, _| {
                let was = hold.replace(Hold::None);
                grow(1.0);
                if matches!(was, Hold::Down | Hold::Dragging)
                    && let (Some(at), Some(f)) = (place(g, x), on_seek.borrow().as_ref())
                {
                    f(at, Touch::Lets);
                }
            });
        }
        area.add_controller(drag);
        SeekLine { area, fraction, head: Rc::default(), looks: Rc::default(), active, hold, on_seek }
    }

    /// Sets who is told where the finger is, as a part of the length.
    pub fn on_seek(&self, f: impl Fn(f64, Touch) + 'static) {
        *self.on_seek.borrow_mut() = Some(Box::new(f));
    }

    /// Moves the position. The finger, while it is on it, knows better.
    pub fn set(&self, fraction: f64) {
        self.head.set(None);
        self.show(fraction);
    }

    fn show(&self, fraction: f64) {
        if self.hold.get() != Hold::Dragging && self.fraction.replace(fraction) != fraction {
            self.area.queue_draw();
        }
    }

    /// Nothing plays any more: goes back to the start.
    pub fn rest(&self) {
        let away = self.fraction.get() > 0.0;
        self.set(0.0);
        if away {
            motion::fade(&self.area);
        }
    }

    /// Goes with what plays, evenly from one report to the next. Without
    /// movement it is where the last report says.
    pub fn follow(&self, head: Playhead) {
        let now = Instant::now();
        if !head.is_playing() || !motion::is_on() {
            return self.set(head.fraction(now));
        }
        self.head.set(Some(head));
        self.show(head.after(self.fraction.get(), now));
        if self.looks.replace(true) {
            return;
        }
        let every = head.interval(self.area.width());
        let (head, looks, fraction, hold) = (self.head.clone(), self.looks.clone(), self.fraction.clone(), self.hold.clone());
        let weak = self.area.downgrade();
        glib::timeout_add_local(every, move || {
            // It ends by itself out of sight, and the next report has it go on.
            let area = weak.upgrade().filter(|area| area.is_mapped() && motion::is_on());
            let (Some(area), Some(head)) = (area, head.get()) else {
                looks.set(false);
                return glib::ControlFlow::Break;
            };
            let to = head.after(fraction.get(), Instant::now());
            if hold.get() != Hold::Dragging && fraction.replace(to) != to {
                area.queue_draw();
            }
            // Another speed has another rhythm.
            if head.interval(area.width()) == every {
                return glib::ControlFlow::Continue;
            }
            looks.set(false);
            glib::ControlFlow::Break
        });
    }

    pub fn set_active(&self, active: bool) {
        if self.active.replace(active) != active {
            self.area.queue_draw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_fit_the_width() {
        assert_eq!(bar_count(158.0), 32);
        assert_eq!(bar_count(240.0), 48);
        assert_eq!(bar_count(157.0), 31);
        assert_eq!(bar_count(0.0), 1);
        // 64 samples in 32 bars: each is the louder of its two.
        let samples: Vec<u8> = (0..64).map(|i| if i % 2 == 0 { i } else { 0 }).collect();
        let drawn = bars(&samples, 32);
        assert_eq!(drawn.len(), 32);
        assert!(drawn.iter().enumerate().all(|(i, v)| *v == i as u8 * 2));
        // No peak is lost, whatever the numbers.
        for count in [1, 7, 32, 48, 64, 100] {
            let mut samples = vec![5u8; 48];
            samples[31] = 99;
            let drawn = bars(&samples, count);
            assert_eq!((drawn.len(), drawn.iter().max()), (count, Some(&99)));
        }
        assert!(bars(&[], 32).is_empty());
    }

    #[test]
    fn pattern_is_stable_per_id_and_not_flat() {
        let one = pattern("3EB0A1");
        assert_eq!(one, pattern("3EB0A1"));
        assert_ne!(one, pattern("3EB0A2"));
        for id in ["", "m-voice-1", "3EB0A1", "$abc:example.org"] {
            let drawn = pattern(id);
            assert_eq!(drawn.len(), 64);
            let (low, high) = (drawn.iter().min().unwrap(), drawn.iter().max().unwrap());
            assert!(*high <= 80 && *low >= 10 && high - low >= 20, "{id}: {low} to {high}");
        }
    }

    #[test]
    fn the_bar_under_the_play_head_fills_little_by_little() {
        assert_eq!(played(0, 4, 0.0), 0.0);
        assert_eq!(played(0, 4, 0.25), 1.0);
        assert_eq!(played(1, 4, 0.375), 0.5);
        assert_eq!(played(2, 4, 0.375), 0.0);
        assert_eq!(played(3, 4, 1.0), 1.0);
    }
}
