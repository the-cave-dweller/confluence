//! Motion of the interface, and turning it off.
//!
//! Two rules keep every screen right whatever the setting is:
//!
//! 1. State first, motion second. A change is made at once and complete; the
//!    animation is a one-shot decoration on top of it. Nothing waits for an
//!    animation to end, so nothing can be left half way.
//! 2. Every style rule that moves something lives in `motion.css`, which is
//!    only loaded while motion is on.
//!
//! "Off" also switches `gtk-enable-animations` off for this process, which
//! makes the toolkit's own transitions jump to their end.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, glib};
use serde::{Deserialize, Deserializer, Serialize};

/// Small things under the finger: icons, pills, badges.
pub const QUICK: u32 = 120;
/// The usual one: a message arriving, the list gliding to its end.
pub const NORMAL: u32 = 180;
/// Large surfaces: the sticker panel, a picture opening.
pub const SLOW: u32 = 240;

const CSS: &str = include_str!("motion.css");

// ---------------------------------------------------------------- setting

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    #[default]
    System,
    On,
    Off,
}

/// How animated stickers and pictures play.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum MediaMotion {
    Always,
    Tap,
    Never,
}

// Read by hand: an unknown word, from a newer version or a typing slip, must
// not make the whole settings file unreadable.
impl<'de> Deserialize<'de> for Motion {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(d)?.as_str() {
            Some("on") => Motion::On,
            Some("off") => Motion::Off,
            _ => Motion::System,
        })
    }
}

/// For `#[serde(deserialize_with)]` on an `Option<MediaMotion>`: anything not
/// known is as if it had not been chosen.
pub fn read_media<'de, D: Deserializer<'de>>(d: D) -> Result<Option<MediaMotion>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)?.as_str() {
        Some("always") => Some(MediaMotion::Always),
        Some("tap") => Some(MediaMotion::Tap),
        Some("never") => Some(MediaMotion::Never),
        _ => None,
    })
}

/// Whether things move, from the user's choice and what the system says.
fn resolve(choice: Motion, system_enabled: bool, system_reduced: bool) -> bool {
    match choice {
        Motion::On => true,
        Motion::Off => false,
        Motion::System => system_enabled && !system_reduced,
    }
}

/// While nothing is chosen, stickers play on their own only where the rest of
/// the interface moves too.
fn resolve_media(choice: Option<MediaMotion>, motion: bool) -> MediaMotion {
    choice.unwrap_or(if motion { MediaMotion::Always } else { MediaMotion::Tap })
}

struct Shared {
    choice: Cell<Motion>,
    media: Cell<Option<MediaMotion>>,
    on: Cell<bool>,
    ready: Cell<bool>,
    applying: Cell<bool>,
    provider: RefCell<Option<gtk::CssProvider>>,
    #[allow(clippy::type_complexity)]
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    /// The same for widgets. Each says whether its own is still there.
    #[allow(clippy::type_complexity)]
    widgets: RefCell<Vec<Rc<dyn Fn(bool) -> bool>>>,
}

thread_local! {
    static SHARED: Shared = const { Shared {
        choice: Cell::new(Motion::System),
        media: Cell::new(None),
        on: Cell::new(true),
        ready: Cell::new(false),
        applying: Cell::new(false),
        provider: RefCell::new(None),
        listeners: RefCell::new(Vec::new()),
        widgets: RefCell::new(Vec::new()),
    } };
}

const ENABLE: &str = "gtk-enable-animations";
/// GTK 4.22 and later. Reached by name: the app asks for 4.12 only.
const REDUCED: &str = "gtk-interface-reduced-motion";

fn has_reduced(settings: &gtk::Settings) -> bool {
    settings.find_property(REDUCED).is_some()
}

fn reads_reduced(settings: &gtk::Settings) -> bool {
    if !has_reduced(settings) {
        return false;
    }
    let value = settings.property_value(REDUCED);
    // An enumeration whose first value, zero, is "no preference".
    glib::EnumValue::from_value(&value).is_some_and(|(_, v)| v.value() != 0)
}

/// Starts watching the system and applies the saved choices. Called once GTK
/// is up, and again whenever the user changes one of them.
pub fn configure(choice: Motion, media: Option<MediaMotion>) {
    let Some(settings) = gtk::Settings::default() else { return };
    let (first, same) = SHARED.with(|s| {
        let same = s.choice.get() == choice && s.media.get() == media;
        s.choice.set(choice);
        s.media.set(media);
        (!s.ready.replace(true), same)
    });
    if first {
        if let Some(display) = gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            // Below the user's own colours, above the toolkit.
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            SHARED.with(|s| *s.provider.borrow_mut() = Some(provider));
        }
        settings.connect_notify_local(Some(ENABLE), |settings, _| apply(settings));
        if has_reduced(&settings) {
            settings.connect_notify_local(Some(REDUCED), |settings, _| apply(settings));
        }
    } else if same {
        return;
    }
    apply(&settings);
}

fn apply(settings: &gtk::Settings) {
    // Writing the properties below comes back here.
    if SHARED.with(|s| s.applying.replace(true)) {
        return;
    }
    // Forget what this program set before, to see what the system says.
    settings.reset_property(ENABLE);
    if has_reduced(settings) {
        settings.reset_property(REDUCED);
    }
    let choice = SHARED.with(|s| s.choice.get());
    let system = settings.is_gtk_enable_animations();
    let on = resolve(choice, system, reads_reduced(settings));
    if on != system {
        settings.set_gtk_enable_animations(on);
    }
    if choice == Motion::On && has_reduced(settings) && reads_reduced(settings) {
        let none = settings.find_property(REDUCED).and_then(|p| glib::EnumClass::with_type(p.value_type())).and_then(|c| c.to_value(0));
        if let Some(none) = none {
            settings.set_property_from_value(REDUCED, &none);
        }
    }
    let (listeners, widgets) = SHARED.with(|s| {
        s.applying.set(false);
        s.on.set(on);
        if let Some(provider) = s.provider.borrow().as_ref() {
            provider.load_from_string(if on { CSS } else { "" });
        }
        (s.listeners.borrow().clone(), s.widgets.borrow().clone())
    });
    for f in listeners {
        f();
    }
    for f in widgets {
        f(true);
    }
}

/// Whether things move right now.
pub fn is_on() -> bool {
    SHARED.with(|s| s.on.get())
}

/// How animated stickers and pictures play right now.
pub fn media() -> MediaMotion {
    SHARED.with(|s| resolve_media(s.media.get(), s.on.get()))
}

/// Runs `f` whenever either answer may have changed. For the whole life of the
/// program: widgets that come and go must hold themselves weakly in it.
pub fn on_change(f: impl Fn() + 'static) {
    SHARED.with(|s| s.listeners.borrow_mut().push(Rc::new(f)));
}

/// The same for as long as a widget is there, which is given to it.
pub fn follow<W: IsA<gtk::Widget>>(widget: &W, f: impl Fn(&W) + 'static) {
    let weak = widget.downgrade();
    let told = move |changed: bool| {
        let widget = weak.upgrade();
        if let Some(widget) = widget.as_ref().filter(|_| changed) {
            f(widget);
        }
        widget.is_some()
    };
    SHARED.with(|s| {
        let mut widgets = s.widgets.borrow_mut();
        widgets.retain(|f| f(false));
        widgets.push(Rc::new(told));
    });
}

// ---------------------------------------------------------------- one-shots

/// Plays a style class once. The widget must look finished without it.
fn play(widget: &impl IsA<gtk::Widget>, class: &'static str, ms: u32) {
    let widget = widget.as_ref();
    if !is_on() || widget.has_css_class(class) {
        return;
    }
    widget.add_css_class(class);
    let weak = widget.downgrade();
    glib::timeout_add_local_once(Duration::from_millis(ms as u64 + 60), move || {
        if let Some(widget) = weak.upgrade() {
            widget.remove_css_class(class);
        }
    });
}

/// A message that has just been put in the list. Never for loaded history.
pub fn arrive(row: &impl IsA<gtk::Widget>, outgoing: bool) {
    play(row, if outgoing { "m-arrive-mine" } else { "m-arrive-theirs" }, NORMAL);
}

/// A small thing that appeared or changed its number: reaction, badge, speed.
pub fn pop(widget: &impl IsA<gtk::Widget>) {
    play(widget, "m-pop", NORMAL);
}

/// A picture or a video taking the whole window.
pub fn open(widget: &impl IsA<gtk::Widget>) {
    play(widget, "m-open", SLOW);
}

/// Something replaced in place: ticks, a picture after its preview.
pub fn fade(widget: &impl IsA<gtk::Widget>) {
    play(widget, "m-fade", QUICK);
}

/// A message pointed at, as when a quote is tapped.
pub fn flash(widget: &impl IsA<gtk::Widget>) {
    play(widget, "m-flash", 1000);
}

/// Something laid over an overlay goes, and is taken from there.
pub fn leave(widget: &impl IsA<gtk::Widget>) {
    // It cannot be seen without the class that lets it go slowly.
    widget.add_css_class("leaving");
    play(widget, "m-leave", QUICK);
    let weak = widget.upcast_ref::<gtk::Widget>().downgrade();
    glib::timeout_add_local_once(Duration::from_millis(QUICK as u64), move || {
        if let Some(widget) = weak.upgrade()
            && let Some(over) = widget.parent().and_downcast::<gtk::Overlay>()
        {
            over.remove_overlay(&widget);
        }
    });
}

/// Another icon in the place of one that was there: it turns in.
pub fn turn(widget: &impl IsA<gtk::Widget>) {
    play(widget, "m-swap", QUICK);
}

/// Changes the icon of a button, turning the new one in.
pub fn swap_icon(button: &impl IsA<gtk::Button>, icon: &str) {
    let button = button.as_ref();
    if button.icon_name().as_deref() == Some(icon) {
        return;
    }
    button.set_icon_name(icon);
    if button.is_mapped()
        && let Some(image) = button.child()
    {
        turn(&image);
    }
}

/// A large picture that comes out of a small one below it.
pub fn grow(widget: &impl IsA<gtk::Widget>) {
    play(widget, "m-grow", NORMAL);
}

/// Runs `f` on a widget and everything in it that has a style class.
pub fn each(widget: &gtk::Widget, class: &str, f: &mut dyn FnMut(&gtk::Widget)) {
    if widget.has_css_class(class) {
        f(widget);
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        each(&c, class, f);
    }
}

/// Says that something is being waited for. Give it words nearby: while
/// nothing moves it is a still picture, and that alone says little.
pub fn busy(size: i32) -> gtk::Widget {
    let holder = adw::Bin::new();
    holder.set_child(Some(&waits(size)));
    follow(&holder, move |holder| holder.set_child(Some(&waits(size))));
    holder.upcast()
}

/// The same with its words, beside it or under it.
pub fn busy_with(size: i32, words: &str, towards: gtk::Orientation) -> gtk::Box {
    let holder = gtk::Box::new(towards, 8);
    holder.set_halign(gtk::Align::Center);
    holder.append(&busy(size));
    holder.append(&gtk::Label::new(Some(words)));
    holder
}

/// Spinners keep turning when the toolkit's animations are off, so the still
/// version is another widget.
fn waits(size: i32) -> gtk::Widget {
    if is_on() {
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(size, size);
        spinner.set_spinning(true);
        spinner.upcast()
    } else {
        let image = gtk::Image::from_icon_name("content-loading-symbolic");
        image.set_pixel_size(size.min(32));
        image.set_size_request(size, size);
        image.upcast()
    }
}

/// The three dots of someone writing.
pub fn typing_dots() -> gtk::Box {
    let dots = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    dots.add_css_class("typing-dots");
    for class in ["m-dot-1", "m-dot-2", "m-dot-3"] {
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("typing-dot");
        dot.add_css_class(class);
        dots.append(&dot);
    }
    dots
}

// ---------------------------------------------------------------- numbers

/// Takes a number from one value to another, and tells `step` of every one on
/// the way. While nothing moves, or the widget is out of sight, it is there at
/// once: `step` then runs before this returns, and must find nothing borrowed.
pub fn between(widget: &impl IsA<gtk::Widget>, from: f64, to: f64, ms: u32, step: impl Fn(f64) + 'static) -> adw::Animation {
    let animation = adw::TimedAnimation::new(widget, from, to, ms, adw::CallbackAnimationTarget::new(step));
    animation.set_easing(adw::Easing::EaseOutCubic);
    animation.play();
    animation.upcast()
}

/// The same for something that a finger let go of so many pixels from its
/// place. It goes back like a spring that does not swing, in less than 250 ms.
pub fn spring_back(widget: &impl IsA<gtk::Widget>, from: f64, step: impl Fn(f64) + 'static) -> adw::Animation {
    // The last thousandth of the way takes this one to 220 ms.
    let spring = adw::SpringParams::new(1.0, 1.0, 1000.0);
    let animation = adw::SpringAnimation::new(widget, from, 0.0, spring, adw::CallbackAnimationTarget::new(step));
    animation.play();
    animation.upcast()
}

// ---------------------------------------------------------------- scrolling

/// Takes a list to its end smoothly, and lets go the moment the user scrolls.
/// The end is looked up on every frame, so rows still settling do no harm.
#[derive(Default)]
pub struct Glide {
    running: RefCell<Option<adw::TimedAnimation>>,
    /// Set around this object's own changes of the adjustment.
    moving: Cell<bool>,
}

fn end_of(adj: &gtk::Adjustment) -> f64 {
    (adj.upper() - adj.page_size()).max(adj.lower())
}

/// How far from the end a glide starts: never more than one page, so opening
/// a distance of a thousand messages takes no longer than one of ten.
fn first_gap(gap: f64, page: f64) -> f64 {
    gap.clamp(0.0, page.max(0.0))
}

impl Glide {
    pub fn new() -> Rc<Glide> {
        Rc::new(Glide::default())
    }

    fn put(&self, adj: &gtk::Adjustment, value: f64) {
        self.moving.set(true);
        adj.set_value(value);
        self.moving.set(false);
    }

    /// For the handler of `value-changed`: `true` when this object moved the
    /// list. Anything else that moves it takes over from the glide.
    pub fn is_own(&self) -> bool {
        if self.moving.get() {
            return true;
        }
        self.stop();
        false
    }

    pub fn stop(&self) {
        // Out of the cell first: nothing below may find it borrowed.
        let running = self.running.borrow_mut().take();
        if let Some(animation) = running {
            animation.pause();
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.borrow().as_ref().is_some_and(|a| a.state() == adw::AnimationState::Playing)
    }

    /// Goes to the end: at once, or gliding when `smooth`.
    pub fn to_end(self: &Rc<Self>, scroller: &gtk::ScrolledWindow, smooth: bool) {
        self.stop();
        let adj = scroller.vadjustment();
        let gap = first_gap(end_of(&adj) - adj.value(), adj.page_size());
        if !smooth || !is_on() || !scroller.is_mapped() || gap < 1.0 {
            self.put(&adj, end_of(&adj));
            return;
        }
        let (weak, target) = (Rc::downgrade(self), adj.downgrade());
        let step = adw::CallbackAnimationTarget::new(move |left| {
            if let (Some(this), Some(adj)) = (weak.upgrade(), target.upgrade()) {
                this.put(&adj, end_of(&adj) - gap * left);
            }
        });
        let animation = adw::TimedAnimation::new(scroller, 1.0, 0.0, NORMAL, step);
        animation.set_easing(adw::Easing::EaseOutCubic);
        *self.running.borrow_mut() = Some(animation.clone());
        animation.play();
    }
}

// ---------------------------------------------------------------- voice notes

/// How far behind what is shown a player may be without that being a place it
/// was sent to.
const WAITS_MS: f64 = 300.0;

/// Where a sound is between two reports of the player, which come a few times
/// a second.
#[derive(Clone, Copy, Debug)]
pub struct Playhead {
    position_ms: f64,
    length_ms: f64,
    rate: f64,
    playing: bool,
    at: Instant,
}

impl Playhead {
    pub fn new(position_ms: u64, length_ms: u64, rate: f64, playing: bool, at: Instant) -> Playhead {
        Playhead { position_ms: position_ms as f64, length_ms: length_ms as f64, rate, playing, at }
    }

    /// Played share, 0 to 1, at a moment. Guesses half a second ahead at most:
    /// a player that stopped reporting is not playing.
    pub fn fraction(&self, now: Instant) -> f64 {
        if self.length_ms <= 0.0 {
            return 0.0;
        }
        let ahead = if self.playing { now.saturating_duration_since(self.at).as_secs_f64().min(0.5) * 1000.0 * self.rate } else { 0.0 };
        ((self.position_ms + ahead) / self.length_ms).clamp(0.0, 1.0)
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The share to show at a moment when `shown` was the last one. A report
    /// that is a little behind it does not take the bars back: they wait there.
    pub fn after(&self, shown: f64, now: Instant) -> f64 {
        let at = self.fraction(now);
        let behind = (shown - at) * self.length_ms;
        if behind > 0.0 && behind < WAITS_MS { shown } else { at }
    }

    /// Time between redraws of a waveform that many pixels wide: one for each
    /// half pixel, between 30 and 5 a second.
    pub fn interval(&self, width: i32) -> Duration {
        let steps = (width.max(1) * 2) as f64;
        let ms = self.length_ms / self.rate.max(0.1) / steps;
        Duration::from_millis(ms.clamp(33.0, 200.0) as u64)
    }
}

/// Loudness samples of the last seconds, newest at the end.
struct Levels {
    samples: VecDeque<u8>,
    last: Instant,
}

const LEVELS: usize = 40;
/// A sample is taken this often.
const SAMPLE_MS: f64 = 100.0;
// The look of a bar, as in the player: 3 wide, 2 apart, 4 to 26 tall.
const BAR: f64 = 3.0;
const PITCH: f64 = 5.0;
const LOW: f64 = 4.0;
const HIGH: f64 = 26.0;

/// Centre and height of each bar that fits, from the newest, which stands at
/// the right edge. `phase` is how far the newest is on its way in, 0 to 1.
fn bars(samples: &VecDeque<u8>, width: f64, phase: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for (i, level) in samples.iter().rev().enumerate() {
        let x = width - BAR / 2.0 - (i as f64 + phase - 1.0) * PITCH;
        if x < BAR / 2.0 {
            break;
        }
        // Not yet inside the drawing.
        if x > width {
            continue;
        }
        let full = LOW + (HIGH - LOW) * (*level as f64 / 100.0);
        out.push((x, if i == 0 { LOW + (full - LOW) * phase } else { full }));
    }
    out
}

/// The bars of a recording in progress. They move only between `start` and
/// `stop`; with motion off each sample is one plain step.
pub struct LiveBars {
    pub area: gtk::DrawingArea,
    levels: Rc<RefCell<Levels>>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
}

impl LiveBars {
    pub fn new() -> LiveBars {
        let area = gtk::DrawingArea::new();
        area.set_content_height(28);
        area.set_hexpand(true);
        area.set_valign(gtk::Align::Center);
        area.add_css_class("voice-wave");
        let levels = Rc::new(RefCell::new(Levels { samples: VecDeque::new(), last: Instant::now() }));
        let shown = levels.clone();
        area.set_draw_func(move |area, cr, width, height| {
            let color = area.color();
            cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, color.alpha() as f64);
            cr.set_line_width(BAR);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            let levels = shown.borrow();
            let phase = if is_on() { (levels.last.elapsed().as_secs_f64() * 1000.0 / SAMPLE_MS).min(1.0) } else { 1.0 };
            let middle = height as f64 / 2.0;
            for (x, tall) in bars(&levels.samples, width as f64, phase) {
                // The round ends add the width of the bar.
                let half = (tall - BAR).max(0.1) / 2.0;
                cr.move_to(x, middle - half);
                cr.line_to(x, middle + half);
            }
            let _ = cr.stroke();
        });
        LiveBars { area, levels, tick: RefCell::new(None) }
    }

    /// Clears the bars and has them move.
    pub fn start(&self) {
        self.levels.borrow_mut().samples.clear();
        self.area.queue_draw();
        self.go_on();
    }

    /// Has them move again after they rested.
    pub fn go_on(&self) {
        self.stop();
        if is_on() {
            let id = self.area.add_tick_callback(|area, _| {
                area.queue_draw();
                glib::ControlFlow::Continue
            });
            *self.tick.borrow_mut() = Some(id);
        }
    }

    /// Adds the loudness of the last tenth of a second, 0 to 100.
    pub fn push(&self, level: u8) {
        {
            let mut levels = self.levels.borrow_mut();
            levels.samples.push_back(level.min(100));
            while levels.samples.len() > LEVELS {
                levels.samples.pop_front();
            }
            levels.last = Instant::now();
        }
        self.area.queue_draw();
    }

    pub fn stop(&self) {
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, Default)]
    #[serde(default)]
    struct File {
        motion: Motion,
        #[serde(deserialize_with = "read_media", skip_serializing_if = "Option::is_none")]
        media_motion: Option<MediaMotion>,
        radius: Option<u32>,
    }

    fn read(text: &str) -> File {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn old_and_odd_files_load() {
        let old = read(r#"{"radius":8}"#);
        assert_eq!((old.motion, old.media_motion, old.radius), (Motion::System, None, Some(8)));
        let odd = read(r#"{"motion":"sometimes","media_motion":3,"radius":8}"#);
        assert_eq!((odd.motion, odd.media_motion, odd.radius), (Motion::System, None, Some(8)));
        let null = read(r#"{"motion":null,"media_motion":null}"#);
        assert_eq!((null.motion, null.media_motion), (Motion::System, None));
    }

    #[test]
    fn choices_survive_a_round_trip() {
        for motion in [Motion::System, Motion::On, Motion::Off] {
            for media_motion in [None, Some(MediaMotion::Always), Some(MediaMotion::Tap), Some(MediaMotion::Never)] {
                let text = serde_json::to_string(&File { motion, media_motion, radius: None }).unwrap();
                let back = read(&text);
                assert_eq!((back.motion, back.media_motion), (motion, media_motion), "{text}");
            }
        }
        assert_eq!(serde_json::to_string(&Motion::Off).unwrap(), r#""off""#);
        assert_eq!(serde_json::to_string(&MediaMotion::Tap).unwrap(), r#""tap""#);
    }

    #[test]
    fn the_user_wins_over_the_system() {
        for (enabled, reduced) in [(true, false), (true, true), (false, false), (false, true)] {
            assert!(resolve(Motion::On, enabled, reduced));
            assert!(!resolve(Motion::Off, enabled, reduced));
            assert_eq!(resolve(Motion::System, enabled, reduced), enabled && !reduced);
        }
    }

    #[test]
    fn stickers_follow_motion_until_chosen() {
        assert_eq!(resolve_media(None, true), MediaMotion::Always);
        assert_eq!(resolve_media(None, false), MediaMotion::Tap);
        // The two settings are apart: either can be on without the other.
        assert_eq!(resolve_media(Some(MediaMotion::Always), false), MediaMotion::Always);
        assert_eq!(resolve_media(Some(MediaMotion::Never), true), MediaMotion::Never);
    }

    #[test]
    fn a_glide_covers_one_page_at_most() {
        assert_eq!(first_gap(60.0, 500.0), 60.0);
        assert_eq!(first_gap(9000.0, 500.0), 500.0);
        assert_eq!(first_gap(-3.0, 500.0), 0.0);
    }

    #[test]
    fn playhead_runs_between_reports() {
        let t = Instant::now();
        let later = |ms| t + Duration::from_millis(ms);
        let head = Playhead::new(1000, 10_000, 2.0, true, t);
        assert!((head.fraction(t) - 0.1).abs() < 1e-9);
        assert!((head.fraction(later(200)) - 0.14).abs() < 1e-9);
        // No further than half a second, whatever the delay.
        assert!((head.fraction(later(60_000)) - 0.2).abs() < 1e-9);
        let paused = Playhead::new(1000, 10_000, 1.0, false, t);
        assert!((paused.fraction(later(400)) - 0.1).abs() < 1e-9);
        assert_eq!(Playhead::new(5, 0, 1.0, true, t).fraction(t), 0.0);
        assert_eq!(Playhead::new(9_990, 10_000, 1.0, true, t).fraction(later(400)), 1.0);
    }

    #[test]
    fn a_report_a_little_behind_does_not_take_the_bars_back() {
        let t = Instant::now();
        let head = |position| Playhead::new(position, 10_000, 1.0, true, t);
        assert_eq!(head(1100).after(0.1, t), 0.11);
        assert_eq!(head(900).after(0.1, t), 0.1);
        // Further back is where somebody sent it, and the start of another.
        assert_eq!(head(600).after(0.1, t), 0.06);
        assert_eq!(head(0).after(0.9, t), 0.0);
    }

    #[test]
    fn waveform_redraws_are_bounded() {
        let t = Instant::now();
        let every = |length| Playhead::new(0, length, 1.0, true, t).interval(158).as_millis();
        assert_eq!(every(2_000), 33);
        assert_eq!(every(31_600), 100);
        assert_eq!(every(600_000), 200);
    }

    #[test]
    fn live_bars_enter_at_the_right() {
        let samples: VecDeque<u8> = [0, 100].into();
        let settled = bars(&samples, 100.0, 1.0);
        assert_eq!(settled, vec![(98.5, HIGH), (93.5, LOW)]);
        // Half way in, everything is half a step to the right and the newest,
        // still outside the drawing, is not drawn.
        assert_eq!(bars(&samples, 100.0, 0.5), vec![(96.0, LOW)]);
        // Only as many as fit.
        let many: VecDeque<u8> = std::iter::repeat_n(50, LEVELS).collect();
        assert_eq!(bars(&many, 50.0, 1.0).len(), 10);
    }
}
