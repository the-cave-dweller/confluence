//! Pictures and videos over the whole window: a page of the main window and
//! not a window of its own, as phone shells do not agree on what to do with a
//! second one.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::*;

use crate::audio::Player;
use crate::bubbles::{LOCAL, clock, day_label, duration, size_text};
use crate::canvas::Canvas;
use crate::client::Client;
use crate::clip::{Clip, Trouble};
use crate::i18n::tr;
use crate::media_tile::{PICTURE_SIDE, quality_mark};
use crate::paging::{self, Back};
use crate::ring::Ring;
use crate::seek_line::{SeekLine, Shape, Touch};
use crate::toasts::Toast;
use crate::transfers::{self, Key, Transfers, View};
use crate::{crossfade, fit, motion, one_file, pictures, stage};

/// The bars go away after this long without the user doing anything.
const REST: Duration = Duration::from_secs(3);
/// Longest side a picture is kept at: enough to look closely, and no more
/// than any graphics card takes as one texture.
const CLOSE_SIDE: u32 = 4096;
/// The same for the frames of one that moves.
const FRAME_SIDE: u32 = 720;
/// How much a turn of the wheel or a key enlarges.
const STEP: f64 = 1.25;
/// How far the arrow keys go in a video.
const SKIP_MS: i64 = 5000;
/// A finger that goes further than this part of the width turns the page,
/// and so does a quick one that has gone at least this many pixels.
const TURN_PART: f64 = 0.25;
const TURN_LEAST: f64 = 40.0;
/// Pixels in a second that make a quick one.
const TURN_SPEED: f64 = 500.0;
/// With fewer pages than this left before the one on show, older ones are
/// asked for.
const PAGES_LEFT: usize = 3;
/// Movement below this is a tap that trembled.
const SLOP: f64 = 8.0;
/// A picture that was dragged down so many pixels goes away.
const FALL: f64 = 80.0;

/// What a finger does to a picture that is not enlarged. It is one thing from
/// the first pixels to the last.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pull {
    Nothing,
    Aside,
    Down,
}

/// What a finger does that has moved so far.
fn pull_of(x: f64, y: f64) -> Pull {
    if x.abs().max(y.abs()) <= SLOP {
        Pull::Nothing
    } else if x.abs() >= y.abs() {
        Pull::Aside
    } else if y > 0.0 {
        Pull::Down
    } else {
        Pull::Nothing
    }
}

/// How much of the black is there behind a picture that is so far down.
fn shade_at(fallen: f64, height: f64) -> f64 {
    (1.0 - fallen.max(0.0) / (height / 2.0).max(1.0)).clamp(0.0, 1.0)
}

/// Which page a finger turns to: 1 the next, -1 the one before, 0 stays.
fn turned(moved: f64, took: Duration, width: f64) -> isize {
    let quick = moved.abs() >= TURN_LEAST && moved.abs() / took.as_secs_f64().max(0.001) >= TURN_SPEED;
    if !quick && moved.abs() < width * TURN_PART {
        0
    } else if moved < 0.0 {
        1
    } else {
        -1
    }
}

/// The messages that are pages here: pictures and videos.
fn is_page(m: &Message) -> bool {
    let Content::Media(media) = &m.content else { return false };
    matches!(media.kind, MediaKind::Image | MediaKind::Video) && !media.path.as_deref().is_some_and(pictures::is_refused)
}

fn media_of(m: &Message) -> Option<&Media> {
    match &m.content {
        Content::Media(media) => Some(media),
        _ => None,
    }
}

/// Takes what the daemon reported into the pages, which are in the order of
/// time, and returns where the one on show is now.
fn take_in(pages: &mut Vec<Message>, at: usize, messages: &[Message]) -> usize {
    let mut shown = pages.get(at).map(|m| m.id.clone());
    for m in messages {
        // One that was sent has another name now, and is the same page.
        if shown.is_some() && shown == m.replaces {
            shown = Some(m.id.clone());
        }
        if let Some(known) = pages.iter_mut().find(|p| p.id == m.id || m.replaces.as_ref() == Some(&p.id)) {
            // One whose media is gone from the message keeps what it had
            // for as long as it is on show.
            if is_page(m) || shown.as_ref() != Some(&m.id) {
                *known = m.clone();
            }
        } else if is_page(m) {
            let place = pages.partition_point(|p| (p.ts, p.order) <= (m.ts, m.order));
            pages.insert(place, m.clone());
        }
    }
    pages.retain(|p| is_page(p) || shown.as_ref() == Some(&p.id));
    shown.and_then(|id| pages.iter().position(|p| p.id == id)).unwrap_or(0)
}

/// Puts a page of older messages, the newest first, before the ones that are
/// here, and returns where the one on show is now.
fn before_these(pages: &mut Vec<Message>, at: usize, older: Vec<Message>) -> usize {
    let shown = pages.get(at).map(|m| m.id.clone());
    let new = |m: &Message| is_page(m) && !pages.iter().any(|p| p.id == m.id);
    let older: Vec<Message> = older.into_iter().filter(new).rev().collect();
    pages.splice(0..0, older);
    // The service goes by the ids of those of one time, as the pictures of an
    // album often are, and may have parted them between two of its pages.
    pages.sort_by_key(|m| (m.ts, m.order));
    shown.and_then(|id| pages.iter().position(|p| p.id == id)).unwrap_or(0)
}

/// The page on show.
struct Page {
    /// It changes when the message gets its name on the network.
    key: RefCell<Key>,
    /// A better copy can take the place of the one it began with.
    media: RefCell<Media>,
    canvas: Canvas,
    clip: RefCell<Option<Rc<Clip>>>,
    /// Its own picture or video is there, and stays until the user leaves
    /// the page, whatever happens to the file.
    open: Cell<bool>,
    /// A video that starts by itself: the one the user tapped.
    starts: Cell<bool>,
    /// Its file was asked for on coming here.
    asked: Cell<bool>,
}

impl Page {
    fn key(&self) -> Key {
        self.key.borrow().clone()
    }

    fn is_video(&self) -> bool {
        self.media.borrow().kind == MediaKind::Video
    }

    fn path(&self) -> Option<String> {
        self.media.borrow().path.clone()
    }
}

/// Whether a file came that shows more than the one on show: the better copy
/// of a picture. One that was deleted takes nothing away.
fn is_newer(shown: &Media, now: &Media) -> bool {
    now.path.is_some() && now.path != shown.path
}

struct Bars {
    top: gtk::Revealer,
    bottom: gtk::Revealer,
    sender: gtk::Label,
    time: gtk::Label,
    /// Says that it is the better copy.
    mark: gtk::Label,
    close: gtk::Button,
    more: gtk::MenuButton,
    full: gtk::Button,
    caption: gtk::Label,
    /// What works a video.
    controls: gtk::Box,
    play: gtk::Button,
    seek: SeekLine,
    position: gtk::Label,
    sound: gtk::Button,
    before: gtk::Button,
    after: gtk::Button,
}

/// What can be done with the file on show. One that cannot is not in the
/// menu.
struct Menu {
    save: gio::SimpleAction,
    open: gio::SimpleAction,
    drop: gio::SimpleAction,
}

pub struct Viewer {
    /// What the window holds: everything else, and this over it.
    pub root: gtk::Overlay,
    /// The page over everything, there while something is open.
    over: gtk::Overlay,
    beneath: gtk::Widget,
    /// The black behind the picture.
    shade: gtk::Box,
    holder: adw::Bin,
    /// Takes a picture back to its place that a finger let go of.
    returns: RefCell<Option<adw::Animation>>,
    /// A finger has the picture off its place, away from the bars.
    falls: Cell<bool>,
    centre: gtk::Box,
    button: gtk::Button,
    ring: Ring,
    note: gtk::Label,
    trouble: gtk::Box,
    trouble_text: gtk::Label,
    bars: Bars,
    menu: Menu,
    client: Client,
    player: Rc<Player>,
    transfers: Rc<Transfers>,
    toast: Toast,
    /// Goes back through the pictures and videos of the conversation.
    back: RefCell<Back>,
    /// Counts the times it was opened, for answers that come late.
    opened: Cell<u64>,
    pages: RefCell<Vec<Message>>,
    at: Cell<usize>,
    page: RefCell<Option<Rc<Page>>>,
    muted: Cell<bool>,
    /// Counts what the user did, to tell when nothing was for a while.
    stirred: Cell<u32>,
    pointer: Cell<(f64, f64)>,
    /// The pointer rests on a bar, or a finger holds the position.
    held: Rc<Cell<bool>>,
    /// The window was made to fill the screen from here.
    filled: Cell<bool>,
    focus: glib::WeakRef<gtk::Widget>,
    /// Told when it covers the window and when it does no more.
    on_cover: RefCell<Option<Box<dyn Fn()>>>,
    me: Weak<Viewer>,
}

fn bar_button(icon: &str, hint: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(hint));
    button.set_valign(gtk::Align::Center);
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.add_css_class("viewer-button");
    button
}

/// A bar that comes and goes without taking room from the picture.
fn bar(child: &impl IsA<gtk::Widget>, at: gtk::Align) -> gtk::Revealer {
    let revealer = gtk::Revealer::new();
    revealer.set_transition_type(gtk::RevealerTransitionType::Crossfade);
    revealer.set_transition_duration(motion::NORMAL);
    revealer.set_child(Some(child));
    revealer.set_valign(at);
    revealer.set_reveal_child(true);
    revealer
}

impl Bars {
    fn new() -> Bars {
        let close = bar_button("window-close-symbolic", tr("Close"));
        let sender = gtk::Label::new(None);
        sender.set_xalign(0.0);
        sender.set_ellipsize(pango::EllipsizeMode::End);
        sender.add_css_class("heading");
        let time = gtk::Label::new(None);
        time.set_xalign(0.0);
        time.set_ellipsize(pango::EllipsizeMode::End);
        time.add_css_class("caption");
        let mark = gtk::Label::new(None);
        mark.set_valign(gtk::Align::Center);
        mark.add_css_class("media-mark");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(&time);
        line.append(&mark);
        let who = gtk::Box::new(gtk::Orientation::Vertical, 0);
        who.set_valign(gtk::Align::Center);
        who.set_hexpand(true);
        who.append(&sender);
        who.append(&line);
        let full = bar_button("view-fullscreen-symbolic", tr("Full screen"));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("viewer-bar");
        let menu = gio::Menu::new();
        for (label, action) in [
            (tr("Save a copy…"), "viewer.save"),
            (tr("Open with another application"), "viewer.open"),
            (tr("Delete from this device"), "viewer.drop"),
        ] {
            let item = gio::MenuItem::new(Some(label), Some(action));
            item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            menu.append_item(&item);
        }
        let more = gtk::MenuButton::new();
        more.set_icon_name("view-more-symbolic");
        more.set_tooltip_text(Some(tr("Menu")));
        more.set_menu_model(Some(&menu));
        more.set_valign(gtk::Align::Center);
        more.add_css_class("flat");
        more.add_css_class("circular");
        more.add_css_class("viewer-menu");
        row.append(&close);
        row.append(&who);
        row.append(&more);
        row.append(&full);

        let play = bar_button("media-playback-start-symbolic", tr("Play"));
        let seek = SeekLine::new(Shape::Line);
        seek.area.set_hexpand(true);
        seek.area.set_content_height(28);
        let position = gtk::Label::new(None);
        position.add_css_class("caption");
        position.add_css_class("numeric");
        let sound = bar_button("audio-volume-high-symbolic", tr("Turn the sound off"));
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        controls.append(&play);
        controls.append(&seek.area);
        controls.append(&position);
        controls.append(&sound);
        let caption = gtk::Label::new(None);
        caption.set_wrap(true);
        caption.set_wrap_mode(pango::WrapMode::WordChar);
        caption.set_lines(6);
        caption.set_ellipsize(pango::EllipsizeMode::End);
        caption.set_justify(gtk::Justification::Center);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.add_css_class("viewer-bar");
        column.append(&caption);
        column.append(&controls);

        let side = |icon, hint, at| {
            let button = gtk::Button::from_icon_name(icon);
            button.set_tooltip_text(Some(hint));
            button.add_css_class("circular");
            button.add_css_class("media-button");
            button.add_css_class("viewer-side");
            button.set_halign(at);
            button.set_valign(gtk::Align::Center);
            button
        };
        Bars {
            top: bar(&row, gtk::Align::Start),
            bottom: bar(&column, gtk::Align::End),
            sender,
            time,
            mark,
            close,
            more,
            full,
            caption,
            controls,
            play,
            seek,
            position,
            sound,
            before: side("go-previous-symbolic", tr("Previous"), gtk::Align::Start),
            after: side("go-next-symbolic", tr("Next"), gtk::Align::End),
        }
    }

    fn show_quality(&self, quality: MediaQuality) {
        let mark = quality_mark(quality);
        self.mark.set_text(mark.unwrap_or_default());
        self.mark.set_visible(mark.is_some());
    }

    fn show(&self, shown: bool) {
        for bar in [&self.top, &self.bottom] {
            bar.set_reveal_child(shown);
            // One that is away lets the finger through to the picture.
            bar.set_can_target(shown);
        }
        self.sides(shown);
    }

    fn sides(&self, shown: bool) {
        for button in [&self.before, &self.after] {
            button.set_visible(shown && button.is_sensitive() && fit::is_wide());
        }
    }
}

impl Viewer {
    /// `content` is everything the window shows otherwise; `toasts` goes over
    /// the page, for texts while it is there.
    pub fn new(
        client: Client,
        player: Rc<Player>,
        transfers: Rc<Transfers>,
        toast: Toast,
        toasts: &adw::ToastOverlay,
        content: &impl IsA<gtk::Widget>,
    ) -> Rc<Viewer> {
        let holder = adw::Bin::new();
        holder.set_hexpand(true);
        holder.set_vexpand(true);
        let ring = Ring::new(52, 22);
        let button = gtk::Button::new();
        button.set_child(Some(&ring.root));
        button.add_css_class("circular");
        button.add_css_class("media-button");
        button.set_halign(gtk::Align::Center);
        let note = gtk::Label::new(None);
        note.add_css_class("media-note");
        note.set_halign(gtk::Align::Center);
        note.set_ellipsize(pango::EllipsizeMode::End);
        let centre = gtk::Box::new(gtk::Orientation::Vertical, 8);
        centre.set_halign(gtk::Align::Center);
        centre.set_valign(gtk::Align::Center);
        centre.append(&button);
        centre.append(&note);
        let trouble_text = gtk::Label::new(None);
        trouble_text.set_wrap(true);
        trouble_text.set_wrap_mode(pango::WrapMode::WordChar);
        trouble_text.set_max_width_chars(36);
        trouble_text.set_justify(gtk::Justification::Center);
        let elsewhere = gtk::Button::with_label(tr("Open with another application"));
        elsewhere.add_css_class("pill");
        elsewhere.set_halign(gtk::Align::Center);
        let trouble = gtk::Box::new(gtk::Orientation::Vertical, 14);
        trouble.add_css_class("viewer-trouble");
        trouble.set_halign(gtk::Align::Center);
        trouble.set_valign(gtk::Align::Center);
        trouble.append(&trouble_text);
        trouble.append(&elsewhere);
        let bars = Bars::new();

        let shade = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        shade.add_css_class("viewer-shade");
        let over = gtk::Overlay::new();
        over.set_child(Some(&shade));
        over.add_overlay(&holder);
        over.add_overlay(&centre);
        over.add_overlay(&trouble);
        over.add_overlay(&bars.before);
        over.add_overlay(&bars.after);
        over.add_overlay(&bars.top);
        over.add_overlay(&bars.bottom);
        over.add_css_class("viewer");
        over.set_focusable(true);
        toasts.set_child(Some(&over));
        toasts.set_visible(false);
        let root = gtk::Overlay::new();
        root.set_child(Some(content));
        root.add_overlay(toasts);

        let this = Rc::new_cyclic(|me| Viewer {
            root,
            over,
            beneath: content.clone().upcast(),
            shade,
            holder,
            returns: RefCell::new(None),
            falls: Cell::new(false),
            centre,
            button,
            ring,
            note,
            trouble,
            trouble_text,
            bars,
            menu: Menu {
                save: gio::SimpleAction::new("save", None),
                open: gio::SimpleAction::new("open", None),
                drop: gio::SimpleAction::new("drop", None),
            },
            client,
            player,
            transfers,
            toast,
            back: RefCell::default(),
            opened: Cell::new(0),
            pages: RefCell::new(Vec::new()),
            at: Cell::new(0),
            page: RefCell::new(None),
            muted: Cell::new(false),
            stirred: Cell::new(0),
            pointer: Cell::new((-1.0, -1.0)),
            held: Rc::new(Cell::new(false)),
            filled: Cell::new(false),
            focus: glib::WeakRef::new(),
            on_cover: RefCell::new(None),
            me: me.clone(),
        });
        this.connect(&elsewhere);
        this
    }

    /// Runs `f` with the viewer on a click.
    fn clicked(&self, button: &gtk::Button, f: impl Fn(&Viewer) + 'static) {
        let weak = self.me.clone();
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                f(&this);
                this.stir();
            }
        });
    }

    fn connect(&self, elsewhere: &gtk::Button) {
        let actions = gio::SimpleActionGroup::new();
        type Run = fn(&Viewer);
        let runs: [(&gio::SimpleAction, Run); 3] = [
            (&self.menu.save, |this| this.with_message(|m| one_file::save_copy(m, &this.root, &this.toast))),
            (&self.menu.open, |this| this.with_message(|m| one_file::open_with(m, &this.root, &this.toast))),
            (&self.menu.drop, Viewer::drop_file),
        ];
        for (action, run) in runs {
            let weak = self.me.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    run(&this);
                }
            });
            actions.add_action(action);
        }
        self.over.insert_action_group("viewer", Some(&actions));
        // The bars stay while the menu is there.
        let (held, weak) = (self.held.clone(), self.me.clone());
        self.bars.more.connect_active_notify(move |more| {
            held.set(more.is_active());
            if let Some(this) = weak.upgrade() {
                this.stir();
            }
        });
        self.clicked(&self.bars.close, Viewer::close);
        self.clicked(&self.bars.full, Viewer::toggle_full_screen);
        self.clicked(&self.bars.before, |this| this.go(-1));
        self.clicked(&self.bars.after, |this| this.go(1));
        self.clicked(&self.bars.play, Viewer::toggle_play);
        self.clicked(&self.button, Viewer::centre_tapped);
        self.clicked(elsewhere, Viewer::open_elsewhere);
        self.clicked(&self.bars.sound, |this| {
            this.muted.set(!this.muted.get());
            if let Some(clip) = this.clip() {
                clip.set_muted(this.muted.get());
            }
        });
        let weak = self.me.clone();
        self.bars.seek.on_seek(move |to, touch| {
            let Some(this) = weak.upgrade() else { return };
            this.held.set(touch == Touch::Drags);
            if let Some(clip) = this.clip() {
                clip.seek(to, touch == Touch::Drags);
            }
            this.stir();
        });
        for bar in [&self.bars.top, &self.bars.bottom] {
            let rests = gtk::EventControllerMotion::new();
            let held = self.held.clone();
            rests.connect_enter(move |_, _, _| held.set(true));
            let (held, weak) = (self.held.clone(), self.me.clone());
            rests.connect_leave(move |_| {
                held.set(false);
                if let Some(this) = weak.upgrade() {
                    this.stir();
                }
            });
            bar.add_controller(rests);
        }
        self.gestures();
        // Two sounds at once are none: what the user started last goes on.
        let weak = self.me.clone();
        self.player.listen(move |state| {
            let Some(this) = weak.upgrade() else { return false };
            if state.playing
                && !state.waiting
                && let Some(clip) = this.clip()
            {
                clip.play(false);
            }
            true
        });
    }

    fn gestures(&self) {
        let moves = gtk::EventControllerMotion::new();
        let weak = self.me.clone();
        moves.connect_motion(move |_, x, y| {
            // The toolkit reports the pointer again when what is under it
            // changes; only when it is elsewhere has it moved.
            if let Some(this) = weak.upgrade()
                && this.pointer.replace((x, y)) != (x, y)
            {
                this.stir();
            }
        });
        self.over.add_controller(moves);

        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak = self.me.clone();
        wheel.connect_scroll(move |wheel, _, dy| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            if !wheel.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            if let Some(canvas) = this.canvas() {
                let point = Some(this.pointer.get()).filter(|(x, _)| *x >= 0.0);
                canvas.set_zoom(canvas.zoom() * STEP.powf(-dy), point);
            }
            glib::Propagation::Stop
        });
        self.holder.add_controller(wheel);

        // Whether two fingers are, or have just been, on the picture: the one
        // that is lifted last must not turn the page.
        let pinched = Rc::new(Cell::new(false));
        let pinch = gtk::GestureZoom::new();
        let from = Rc::new(Cell::new(1.0));
        let (weak, start, two) = (self.me.clone(), from.clone(), pinched.clone());
        pinch.connect_begin(move |_, _| {
            two.set(true);
            let Some(this) = weak.upgrade() else { return };
            this.falls.set(false);
            if let Some(canvas) = this.canvas() {
                this.straighten(&canvas);
                start.set(canvas.zoom());
            }
        });
        let weak = self.me.clone();
        pinch.connect_scale_changed(move |pinch, scale| {
            if let Some(canvas) = weak.upgrade().and_then(|this| this.canvas()) {
                canvas.set_zoom(from.get() * scale, pinch.bounding_box_center());
            }
        });
        self.holder.add_controller(pinch);

        let drag = gtk::GestureDrag::new();
        let (began, off) = (Rc::new(Cell::new(Instant::now())), Rc::new(Cell::new((0.0, 0.0))));
        let pull = Rc::new(Cell::new(Pull::Nothing));
        let (weak, two, start, from) = (self.me.clone(), pinched.clone(), began.clone(), off.clone());
        let pulls = pull.clone();
        drag.connect_drag_begin(move |_, _, _| {
            two.set(false);
            pulls.set(Pull::Nothing);
            start.set(Instant::now());
            if let Some(canvas) = weak.upgrade().and_then(|this| this.canvas()) {
                from.set(canvas.offset());
            }
        });
        let (weak, two, pulls) = (self.me.clone(), pinched.clone(), pull.clone());
        drag.connect_drag_update(move |_, x, y| {
            let Some(this) = weak.upgrade() else { return };
            let Some(canvas) = this.canvas().filter(|_| !two.get()) else { return };
            if canvas.is_close() {
                let (from_x, from_y) = off.get();
                return canvas.move_to((from_x + x, from_y + y));
            }
            if pulls.get() == Pull::Nothing {
                pulls.set(pull_of(x, y));
                match pulls.get() {
                    Pull::Nothing => return,
                    Pull::Aside => this.straighten(&canvas),
                    Pull::Down => {
                        this.straighten(&canvas);
                        this.falls.set(true);
                        this.bars.show(false);
                    }
                }
            }
            if pulls.get() == Pull::Down {
                return this.fall(&canvas, y.max(0.0));
            }
            // Where there is no other page it gives way only a little.
            let there = this.neighbour(if x < 0.0 { 1 } else { -1 }).is_some();
            canvas.slide(if there { x } else { x / 4.0 });
        });
        let weak = self.me.clone();
        drag.connect_drag_end(move |_, x, y| {
            let Some(this) = weak.upgrade() else { return };
            this.falls.set(false);
            let Some(canvas) = this.canvas() else { return };
            if pinched.get() || canvas.is_close() {
                return this.straighten(&canvas);
            }
            match pull.replace(Pull::Nothing) {
                Pull::Nothing => {}
                Pull::Down if y >= FALL => this.close(),
                Pull::Down => {
                    this.let_go(&canvas);
                    this.stir();
                }
                Pull::Aside => {
                    let way = turned(x, began.get().elapsed(), canvas.width() as f64);
                    if this.neighbour(way).is_some_and(|_| way != 0) { this.go(way) } else { this.let_go(&canvas) }
                }
            }
        });
        self.holder.add_controller(drag);

        let tap = gtk::GestureClick::new();
        let weak = self.me.clone();
        tap.connect_released(move |_, times, x, y| {
            let Some(this) = weak.upgrade() else { return };
            this.stir();
            let Some(canvas) = this.canvas() else { return };
            if times == 2 {
                canvas.toggle_zoom((x, y));
            } else {
                // One that stands still may play again.
                stage::tapped(&canvas.picture());
            }
        });
        self.holder.add_controller(tap);
    }

    /// Has a picture be so far down, with less black behind it and without the
    /// button that stands in its middle otherwise.
    fn fall(&self, canvas: &Canvas, by: f64) {
        canvas.fall(by);
        self.shade.set_opacity(shade_at(by, self.over.height() as f64));
        self.centre.set_opacity(if by > 0.0 { 0.0 } else { 1.0 });
    }

    /// A picture is in its place at once, wherever a finger had it.
    fn straighten(&self, canvas: &Canvas) {
        if let Some(returns) = self.returns.take() {
            returns.pause();
        }
        canvas.slide(0.0);
        self.fall(canvas, 0.0);
    }

    /// A finger let go of a picture, which goes back to its place.
    fn let_go(&self, canvas: &Canvas) {
        let (aside, down) = (canvas.slid(), canvas.fallen());
        let far = if aside.abs() > down { aside } else { down };
        if let Some(before) = self.returns.take() {
            before.pause();
        }
        let (weak, of) = (self.me.clone(), canvas.downgrade());
        let step = move |at: f64| {
            // The black behind it may be of another page by now.
            let (Some(this), Some(canvas)) = (weak.upgrade(), of.upgrade()) else { return };
            if aside.abs() > down {
                canvas.slide(at);
            } else if this.canvas().as_ref() == Some(&canvas) {
                this.fall(&canvas, at.max(0.0));
            }
        };
        self.returns.replace(Some(motion::spring_back(canvas, far, step)));
    }

    /// Has the viewer take the keys of its window while it is open.
    pub fn listen_to(&self, window: &adw::ApplicationWindow) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (weak, of) = (self.me.clone(), window.downgrade());
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let (Some(this), Some(window)) = (weak.upgrade(), of.upgrade()) else { return glib::Propagation::Proceed };
            // A call comes up over the picture, and its keys are its own.
            if !this.is_open() || window.visible_dialog().is_some() {
                return glib::Propagation::Proceed;
            }
            this.key(key, modifiers)
        });
        window.add_controller(keys);
        let weak = self.me.clone();
        window.connect_fullscreened_notify(move |window| {
            if let Some(this) = weak.upgrade() {
                let icon = if window.is_fullscreen() { "view-restore-symbolic" } else { "view-fullscreen-symbolic" };
                motion::swap_icon(&this.bars.full, icon);
            }
        });
    }

    fn key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
        let control = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let video = self.clip().filter(|clip| clip.trouble().is_none());
        match key {
            gdk::Key::Escape => {
                self.close();
                return glib::Propagation::Stop;
            }
            gdk::Key::F11 => self.toggle_full_screen(),
            // It would open the menu of the list beneath.
            gdk::Key::F10 => {}
            gdk::Key::Page_Up => self.go(-1),
            gdk::Key::Page_Down => self.go(1),
            gdk::Key::Left | gdk::Key::Right if !modifiers.contains(gdk::ModifierType::ALT_MASK) => {
                let way = if key == gdk::Key::Right { 1 } else { -1 };
                let canvas = self.canvas().filter(|canvas| canvas.is_close());
                if let Some(canvas) = canvas {
                    let (x, y) = canvas.offset();
                    canvas.move_to((x - way as f64 * canvas.width() as f64 / 5.0, y));
                } else if let Some(clip) = video {
                    clip.skip(SKIP_MS * way as i64);
                } else {
                    self.go(way);
                }
            }
            gdk::Key::Up | gdk::Key::Down if self.canvas().is_some_and(|canvas| canvas.is_close()) => {
                if let Some(canvas) = self.canvas() {
                    let way = if key == gdk::Key::Down { -1.0 } else { 1.0 };
                    let (x, y) = canvas.offset();
                    canvas.move_to((x, y + way * canvas.height() as f64 / 5.0));
                }
            }
            gdk::Key::plus | gdk::Key::KP_Add | gdk::Key::equal => self.zoom_by(STEP),
            gdk::Key::minus | gdk::Key::KP_Subtract => self.zoom_by(1.0 / STEP),
            gdk::Key::_0 | gdk::Key::KP_0 => self.zoom_by(0.0),
            gdk::Key::space | gdk::Key::KP_Space if video.is_some() => self.toggle_play(),
            // To quit, to go through the buttons, to press one.
            _ if control => return glib::Propagation::Proceed,
            _ => {
                self.stir();
                return glib::Propagation::Proceed;
            }
        }
        self.stir();
        glib::Propagation::Stop
    }

    fn zoom_by(&self, factor: f64) {
        if let Some(canvas) = self.canvas() {
            canvas.set_zoom(canvas.zoom() * factor, None);
        }
    }

    fn canvas(&self) -> Option<Canvas> {
        self.page.borrow().as_ref().map(|page| page.canvas.clone())
    }

    fn clip(&self) -> Option<Rc<Clip>> {
        self.page.borrow().as_ref().and_then(|page| page.clip.borrow().clone())
    }

    pub fn is_open(&self) -> bool {
        self.page.borrow().is_some()
    }

    fn window(&self) -> Option<adw::ApplicationWindow> {
        self.root.root().and_downcast::<adw::ApplicationWindow>()
    }

    /// Opens on the message `id` of those of a conversation, which are given
    /// in the order of time. A video that the user tapped plays at once.
    pub fn open(&self, messages: impl IntoIterator<Item = Message>, id: &str) {
        let pages: Vec<Message> = messages.into_iter().filter(is_page).collect();
        let Some(at) = pages.iter().position(|m| m.id == id) else { return };
        let first = !self.is_open();
        *self.back.borrow_mut() = Back::before(pages.first());
        self.opened.set(self.opened.get() + 1);
        *self.pages.borrow_mut() = pages;
        self.at.set(at);
        if first {
            if let Some(focused) = self.window().and_then(|window| gtk::prelude::GtkWindowExt::focus(&window)) {
                self.focus.set(Some(&focused));
            }
            // What lies beneath gets no key and no focus.
            self.beneath.set_can_focus(false);
            if let Some(toasts) = self.over.parent() {
                toasts.set_visible(true);
            }
        }
        self.show_page(true);
        if first {
            self.over.grab_focus();
            motion::open(&self.over);
            self.covered();
        }
    }

    /// Sets who hears that the conversation went out of sight or came back.
    pub fn on_cover(&self, f: impl Fn() + 'static) {
        *self.on_cover.borrow_mut() = Some(Box::new(f));
    }

    fn covered(&self) {
        if let Some(f) = self.on_cover.borrow().as_ref() {
            f();
        }
    }

    /// Goes away and leaves everything as it was.
    pub fn close(&self) {
        // The video stops with its page.
        if self.page.borrow_mut().take().is_none() {
            return;
        }
        self.holder.set_child(gtk::Widget::NONE);
        self.pages.borrow_mut().clear();
        self.stirred.set(self.stirred.get().wrapping_add(1));
        self.held.set(false);
        if self.filled.replace(false)
            && let Some(window) = self.window()
        {
            window.unfullscreen();
        }
        if let Some(toasts) = self.over.parent() {
            toasts.set_visible(false);
        }
        self.beneath.set_can_focus(true);
        if let Some(focused) = self.focus.upgrade() {
            focused.grab_focus();
        }
        self.focus.set(gtk::Widget::NONE);
        self.covered();
    }

    /// Stops a video that plays: a call needs the ears.
    pub fn pause(&self) {
        if let Some(clip) = self.clip() {
            clip.play(false);
        }
    }

    /// The window changed between phone and desktop.
    pub fn refit(&self) {
        if self.is_open() {
            self.dress_bars();
            self.bars.sides(self.bars.top.reveals_child());
        }
    }

    fn neighbour(&self, way: isize) -> Option<usize> {
        let to = self.at.get().checked_add_signed(way)?;
        (to < self.pages.borrow().len()).then_some(to)
    }

    fn go(&self, way: isize) {
        if way != 0
            && let Some(to) = self.neighbour(way)
        {
            self.at.set(to);
            self.show_page(false);
        }
    }

    /// Builds the page of the message at `at`. `tapped`: the user opened that
    /// very one, and did not just come by.
    fn show_page(&self, tapped: bool) {
        let Some(m) = self.pages.borrow().get(self.at.get()).cloned() else { return };
        let Some(media) = media_of(&m).cloned() else { return };
        let canvas = Canvas::new();
        canvas.set_own_size(media.width.unwrap_or(0) as f64, media.height.unwrap_or(0) as f64);
        // Until the file is open, what the conversation shows of it.
        let small = media.path.as_deref().and_then(|path| pictures::kept(path, PICTURE_SIDE)).map(|picture| picture.texture);
        if let Some(small) = small.or_else(|| media.thumbnail.as_deref().and_then(pictures::load)) {
            if media.width.is_none() || media.height.is_none() {
                canvas.set_own_size(small.width() as f64, small.height() as f64);
            }
            canvas.picture().set_paintable(Some(&small));
        }
        let page = Rc::new(Page {
            key: RefCell::new(transfers::key_of(&m)),
            media: RefCell::new(media),
            canvas,
            clip: RefCell::new(None),
            open: Cell::new(false),
            starts: Cell::new(tapped),
            asked: Cell::new(false),
        });
        self.fall(&page.canvas, 0.0);
        self.holder.set_child(Some(&page.canvas));
        motion::fade(&page.canvas);
        // The one before goes, and with it its video.
        *self.page.borrow_mut() = Some(page.clone());

        let name = if m.outgoing { tr("You") } else { &m.sender_name };
        self.bars.sender.set_text(name);
        self.bars.time.set_text(&format!("{}, {}", day_label(m.ts), clock(m.ts)));
        self.dress(&page);
        self.follow_transfer(&page);
        self.refresh();
        self.stir();
        self.look_back();
    }

    /// Shows how the file of a page comes, for as long as it is on show.
    fn follow_transfer(&self, page: &Page) {
        let weak = self.me.clone();
        self.transfers.listen(page.key(), &page.canvas, move |canvas| {
            if let Some(this) = weak.upgrade()
                && this.canvas().as_ref() == Some(canvas)
            {
                this.refresh();
            }
        });
    }

    fn dress_bars(&self) {
        let wide = fit::is_wide();
        self.bars.close.set_icon_name(if wide { "window-close-symbolic" } else { "go-previous-symbolic" });
        self.bars.full.set_visible(wide);
    }

    /// Sets the bars for a page.
    fn dress(&self, page: &Page) {
        self.dress_bars();
        let media = page.media.borrow();
        self.bars.show_quality(media.quality);
        let caption = media.caption.as_deref().filter(|caption| !caption.is_empty());
        self.bars.caption.set_text(caption.unwrap_or_default());
        self.bars.caption.set_visible(caption.is_some());
        self.bars.controls.set_visible(false);
        self.bars.bottom.set_visible(caption.is_some());
        self.bars.before.set_sensitive(self.neighbour(-1).is_some());
        self.bars.after.set_sensitive(self.neighbour(1).is_some());
        self.dress_menu(page);
    }

    /// The buttons to both sides, for the pages there are now.
    fn dress_sides(&self) {
        self.bars.before.set_sensitive(self.neighbour(-1).is_some());
        self.bars.after.set_sensitive(self.neighbour(1).is_some());
        self.bars.sides(self.bars.top.reveals_child());
    }

    /// What can be done with the file of a page: nothing until it is here.
    fn dress_menu(&self, page: &Page) {
        let message = self.pages.borrow().get(self.at.get()).cloned();
        let here = page.open.get() || self.transfers.view(&page.key(), &page.media.borrow()) == View::Here;
        let leaves = here && message.is_some_and(|m| one_file::may_leave(&m));
        let path = page.path();
        self.menu.save.set_enabled(leaves);
        self.menu.open.set_enabled(leaves);
        let ours = here && self.client.has(feature::STORAGE) && path.as_deref().is_some_and(one_file::is_ours);
        self.menu.drop.set_enabled(ours && !page.key().2.starts_with(LOCAL));
        let any = [&self.menu.save, &self.menu.open, &self.menu.drop].iter().any(|action| action.is_enabled());
        self.bars.more.set_visible(any);
    }

    /// Saves, opens or deletes the file on show.
    fn with_message(&self, f: impl FnOnce(&Message)) {
        let message = self.pages.borrow().get(self.at.get()).cloned();
        if let Some(message) = message {
            f(&message);
        }
    }

    fn drop_file(&self) {
        let Some(page) = self.page.borrow().clone() else { return };
        let (client, toast, weak) = (self.client.clone(), self.toast.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            if !one_file::drop_file(&client, page.key(), &toast).await {
                return;
            }
            // Unless the user went on to another one meanwhile.
            if let Some(this) = weak.upgrade()
                && this.page.borrow().as_ref().is_some_and(|now| now.key() == page.key())
            {
                this.close();
            }
        });
    }

    /// Asks for pictures and videos from before the ones that are here, when
    /// the user is about to run out of them.
    fn look_back(&self) {
        if self.at.get() >= PAGES_LEFT || !self.client.has(feature::SEARCH) {
            return;
        }
        let Some((account, chat, _)) = self.page.borrow().as_ref().map(|page| page.key()) else { return };
        let Some((before, before_id)) = self.back.borrow_mut().ask() else { return };
        let kinds = vec![MediaKind::Image, MediaKind::Video];
        let request = Request::ListMedia { account, chat, kinds, before, before_id, limit: paging::MEDIA };
        let (client, weak, turn) = (self.client.clone(), self.me.clone(), self.opened.get());
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let Some(this) = weak.upgrade().filter(|this| this.opened.get() == turn) else { return };
            match reply {
                Ok(Reply::Messages { messages, more }) => {
                    this.back.borrow_mut().took(&messages, more);
                    let at = before_these(&mut this.pages.borrow_mut(), this.at.get(), messages);
                    this.at.set(at);
                    this.dress_sides();
                }
                Ok(_) => this.back.borrow_mut().end(),
                Err(e) => {
                    log::warn!("[viewer] asking for older pictures: {e:#}");
                    this.back.borrow_mut().failed();
                }
            }
        });
    }

    /// Shows the page for what is known of its file.
    fn refresh(&self) {
        let Some(page) = self.page.borrow().clone() else { return };
        if page.open.get() {
            return self.follow_clip();
        }
        let view = self.transfers.view(&page.key(), &page.media.borrow());
        self.trouble.set_visible(false);
        self.dress_menu(&page);
        if view == View::Here {
            page.open.set(true);
            // Its age counts from when it is looked at, and a better copy of
            // it comes now if there is one.
            if self.client.has(feature::TRANSFERS) {
                self.client.send(transfers::fetch(page.key()));
            }
            self.centre.set_visible(false);
            if page.is_video() { self.open_clip(&page) } else { self.open_picture(&page) }
            return;
        }
        if !page.asked.replace(true) && !matches!(view, View::Gone) && !view.is_coming() {
            self.fetch(&page);
        }
        let (icon, hint) = match view {
            View::Waiting | View::Downloading { .. } => ("media-playback-stop-symbolic", tr("Stop")),
            View::Failed => ("view-refresh-symbolic", tr("Try again")),
            View::Gone => ("image-missing-symbolic", tr("Try again")),
            View::Here | View::NotHere => ("folder-download-symbolic", tr("Download")),
        };
        self.ring.show(icon, view);
        self.button.set_tooltip_text(Some(hint));
        let note = match view {
            View::Failed => tr("Could not download").to_string(),
            View::Gone => tr("No longer on the server").to_string(),
            View::Waiting | View::Downloading { .. } => match view.percent() {
                Some(percent) => format!("{percent} %"),
                None => tr("Downloading…").to_string(),
            },
            View::Here | View::NotHere => page.media.borrow().size.filter(|bytes| *bytes > 0).map(size_text).unwrap_or_default(),
        };
        self.note.set_text(&note);
        self.note.set_visible(!note.is_empty());
        self.centre.set_visible(true);
    }

    fn fetch(&self, page: &Page) {
        let (client, weak) = (self.client.clone(), self.me.clone());
        let request = transfers::fetch(page.key());
        glib::spawn_future_local(async move {
            let Err(e) = client.request(request).await else { return };
            log::info!("[viewer] the file did not come: {e:#}");
            // The message says that it failed, and the page with it. An
            // older service only answers.
            if let Some(this) = weak.upgrade().filter(|this| !this.client.has(feature::TRANSFERS)) {
                crate::audio::tell_failed_fetch(&this.toast, &e);
            }
        });
    }

    fn centre_tapped(&self) {
        let Some(page) = self.page.borrow().clone() else { return };
        if page.open.get() {
            self.toggle_play();
        } else if self.transfers.view(&page.key(), &page.media.borrow()).is_coming() {
            self.transfers.cancel(page.key());
        } else {
            self.fetch(&page);
        }
    }

    fn open_picture(&self, page: &Rc<Page>) {
        let Some(path) = page.path() else { return };
        let (weak, toast) = (Rc::downgrade(page), self.toast.clone());
        glib::spawn_future_local(async move {
            let picture = pictures::fitted(&path, CLOSE_SIDE).await;
            // A better copy may have come while this one was read.
            let Some(page) = weak.upgrade().filter(|page| page.path().as_ref() == Some(&path)) else { return };
            let Some(picture) = picture else {
                log::warn!("[viewer] a picture cannot be drawn");
                return toast(tr("Could not open the file").to_string());
            };
            page.canvas.set_own_size(picture.width as f64, picture.height as f64);
            crossfade::show(&page.canvas.picture(), None, &picture.texture);
            if pictures::is_animated(&path) {
                stage::animate_at(&page.canvas.picture(), &path, stage::Role::Opened, FRAME_SIDE);
            }
        });
    }

    fn open_clip(&self, page: &Rc<Page>) {
        let Some(path) = page.path() else { return };
        self.bars.controls.set_visible(true);
        self.bars.bottom.set_visible(true);
        self.bars.seek.set(0.0);
        let starts = page.starts.get();
        if starts {
            self.player.pause();
        }
        let canvas = page.canvas.downgrade();
        let (weak, of) = (self.me.clone(), Rc::downgrade(page));
        let clip = Clip::open(
            &path,
            starts,
            move |texture, width, height| {
                if let Some(canvas) = canvas.upgrade() {
                    canvas.set_own_size(width, height);
                    canvas.picture().set_paintable(Some(texture));
                }
            },
            move |clip| {
                let (Some(this), Some(page)) = (weak.upgrade(), of.upgrade()) else { return };
                let mine = this.page.borrow().as_ref().is_some_and(|now| Rc::ptr_eq(now, &page));
                if mine {
                    this.follow(clip);
                }
            },
        );
        match clip {
            Ok(clip) => {
                clip.set_muted(self.muted.get());
                *page.clip.borrow_mut() = Some(clip);
            }
            Err(e) => {
                log::warn!("[viewer] the video does not open: {e:#}");
                self.tell_trouble(Trouble::Other);
            }
        }
        self.follow_clip();
    }

    fn follow_clip(&self) {
        if let Some(clip) = self.clip() {
            self.follow(&clip);
        }
    }

    /// Shows what a video is doing.
    fn follow(&self, clip: &Clip) {
        if let Some(trouble) = clip.trouble() {
            return self.tell_trouble(trouble);
        }
        let playing = clip.is_playing();
        let length = clip.duration_ms();
        motion::swap_icon(&self.bars.play, if playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        self.bars.play.set_tooltip_text(Some(tr(if playing { "Pause" } else { "Play" })));
        self.bars.position.set_text(&format!("{} / {}", duration(clip.position_ms()), duration(length)));
        self.bars.seek.set(if length > 0 { clip.position_ms() as f64 / length as f64 } else { 0.0 });
        self.bars.seek.set_active(length > 0);
        let muted = clip.is_muted();
        motion::swap_icon(&self.bars.sound, if muted { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" });
        self.bars.sound.set_tooltip_text(Some(tr(if muted { "Turn the sound on" } else { "Turn the sound off" })));
        self.ring.show("media-playback-start-symbolic", View::Here);
        self.button.set_tooltip_text(Some(tr("Play")));
        self.note.set_visible(false);
        self.centre.set_visible(!playing);
    }

    /// Says over the preview why a video does not play, never a black page.
    fn tell_trouble(&self, trouble: Trouble) {
        self.trouble_text.set_text(match trouble {
            Trouble::Decoder => tr("This video needs a decoder that is not installed (gstreamer1.0-libav)."),
            Trouble::Other => tr("Could not play the video"),
        });
        self.trouble.set_visible(true);
        self.centre.set_visible(false);
        self.bars.controls.set_visible(false);
        self.bars.bottom.set_visible(self.bars.caption.is_visible());
    }

    fn toggle_play(&self) {
        let Some(clip) = self.clip() else { return };
        if !clip.is_playing() {
            self.player.pause();
        }
        clip.play(!clip.is_playing());
    }

    fn open_elsewhere(&self) {
        let path = self.page.borrow().as_ref().and_then(|page| page.path());
        if let Some(path) = path {
            launch(&path, false, &self.root, &self.toast);
        }
    }

    fn toggle_full_screen(&self) {
        let Some(window) = self.window() else { return };
        if window.is_fullscreen() {
            self.filled.set(false);
            window.unfullscreen();
        } else {
            self.filled.set(true);
            window.fullscreen();
        }
    }

    /// The user did something: the bars are there for a while.
    fn stir(&self) {
        if !self.is_open() || self.falls.get() {
            return;
        }
        self.bars.show(true);
        let turn = self.stirred.get().wrapping_add(1);
        self.stirred.set(turn);
        let weak = self.me.clone();
        glib::timeout_add_local_once(REST, move || {
            let Some(this) = weak.upgrade() else { return };
            // They stay while the user holds one, and on a page with
            // nothing to look at.
            let busy = this.held.get() || this.trouble.is_visible();
            if this.stirred.get() == turn && this.is_open() && !busy {
                this.bars.show(false);
            }
        });
    }

    /// Takes in what the daemon reported about messages.
    pub fn messages(&self, account: &str, chat: &str, messages: &[Message]) {
        let Some(page) = self.page.borrow().clone() else { return };
        let key = page.key();
        if key.0 != account || key.1 != chat {
            return;
        }
        let at = take_in(&mut self.pages.borrow_mut(), self.at.get(), messages);
        self.at.set(at);
        if let Some(m) = messages.iter().find(|m| m.replaces.as_ref() == Some(&key.2)) {
            page.key.borrow_mut().2 = m.id.clone();
        }
        self.dress_sides();
        let now = self.pages.borrow().get(at).and_then(media_of).cloned();
        let Some(now) = now else { return };
        self.bars.show_quality(now.quality);
        if !page.open.get() {
            // Its file came, or did not.
            *page.media.borrow_mut() = now;
            return self.refresh();
        }
        let newer = is_newer(&page.media.borrow(), &now);
        if newer {
            *page.media.borrow_mut() = now;
            self.dress_menu(&page);
            // In its place and as large as it is looked at. A video goes on
            // with the copy that plays.
            if !page.is_video() {
                self.open_picture(&page);
            }
        }
    }

    /// A conversation has another id now.
    pub fn renamed(&self, account: &str, old: &str, new: &str) {
        let Some(page) = self.page.borrow().clone() else { return };
        let key = page.key();
        if key.0 != account || key.1 != old {
            return;
        }
        page.key.borrow_mut().1 = new.to_string();
        self.pages.borrow_mut().iter_mut().for_each(|m| m.chat = new.to_string());
        self.follow_transfer(&page);
    }

    /// A message was deleted. The one on show stays until the user goes on.
    pub fn forget(&self, account: &str, chat: &str, id: &str) {
        let Some(page) = self.page.borrow().clone() else { return };
        let key = page.key();
        if key.0 != account || key.1 != chat || key.2 == id {
            return;
        }
        self.pages.borrow_mut().retain(|m| m.id != id);
        let at = self.pages.borrow().iter().position(|m| m.id == key.2).unwrap_or(0);
        self.at.set(at);
        self.dress_sides();
    }
}

/// Opens a file with the application the user has for its kind, or with one
/// they choose now if `ask`.
pub fn launch(path: &str, ask: bool, over: &impl IsA<gtk::Widget>, toast: &Toast) {
    let window = over.root().and_downcast::<gtk::Window>();
    let toast = toast.clone();
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    launcher.set_always_ask(ask);
    launcher.launch(window.as_ref(), gio::Cancellable::NONE, move |result| {
        let Err(e) = result else { return };
        // The user changed their mind in the list of applications.
        if !e.matches(gtk::DialogError::Dismissed) {
            log::warn!("[ui] opening a file: {e}");
            toast(tr("Could not open the file").to_string());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, ts: Timestamp, kind: Option<MediaKind>) -> Message {
        let content = match kind {
            Some(kind) => Content::Media(Media { kind, ..Default::default() }),
            None => Content::Text { body: "x".into() },
        };
        Message { id: id.into(), ts, content, ..Default::default() }
    }

    fn ids(pages: &[Message]) -> Vec<&str> {
        pages.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn a_finger_turns_the_page_when_it_goes_far_or_fast() {
        let slow = Duration::from_secs(2);
        assert_eq!(turned(-90.0, slow, 400.0), 0);
        assert_eq!(turned(-110.0, slow, 400.0), 1);
        assert_eq!(turned(110.0, slow, 400.0), -1);
        // A flick needs little way, but some.
        let quick = Duration::from_millis(60);
        assert_eq!(turned(-50.0, quick, 400.0), 1);
        assert_eq!(turned(50.0, quick, 400.0), -1);
        assert_eq!(turned(-20.0, quick, 400.0), 0);
        assert_eq!(turned(0.0, Duration::ZERO, 400.0), 0);
    }

    #[test]
    fn a_finger_does_one_thing_to_a_picture() {
        assert_eq!(pull_of(3.0, 6.0), Pull::Nothing);
        assert_eq!(pull_of(-20.0, 5.0), Pull::Aside);
        assert_eq!(pull_of(5.0, 20.0), Pull::Down);
        // There is nothing above it.
        assert_eq!(pull_of(5.0, -20.0), Pull::Nothing);
    }

    #[test]
    fn the_black_goes_with_the_picture() {
        assert_eq!(shade_at(0.0, 760.0), 1.0);
        assert_eq!(shade_at(-10.0, 760.0), 1.0);
        assert_eq!(shade_at(190.0, 760.0), 0.5);
        assert_eq!(shade_at(900.0, 760.0), 0.0);
        assert!(shade_at(FALL, 760.0) > 0.7);
    }

    #[test]
    fn the_pages_are_the_pictures_and_videos_in_order() {
        let mut pages = vec![message("a", 10, Some(MediaKind::Image)), message("c", 30, Some(MediaKind::Video))];
        let reported = [
            message("b", 20, Some(MediaKind::Image)),
            message("t", 25, None),
            message("v", 26, Some(MediaKind::Voice)),
            message("d", 40, Some(MediaKind::Image)),
        ];
        // The one on show is the same after others came before it.
        assert_eq!(take_in(&mut pages, 1, &reported), 2);
        assert_eq!(ids(&pages), ["a", "b", "c", "d"]);
    }

    #[test]
    fn the_parts_of_an_album_are_in_the_order_of_their_network() {
        // They share their time.
        let part = |id: &str, order| Message { order, ..message(id, 10, Some(MediaKind::Image)) };
        let mut pages = vec![part("one", 1), part("three", 3)];
        assert_eq!(take_in(&mut pages, 1, &[part("four", 4), part("two", 2)]), 2);
        assert_eq!(ids(&pages), ["one", "two", "three", "four"]);
    }

    #[test]
    fn an_older_album_is_in_the_order_of_its_network_too() {
        // They share their time, and the service sorts them by their ids.
        let part = |id: &str, order| Message { order, ..message(id, 10, Some(MediaKind::Image)) };
        let mut pages = vec![message("z", 20, Some(MediaKind::Image))];
        let first = vec![part("mD", 3), part("mC", 1), message("t", 10, None), part("mB", 4)];
        assert_eq!(before_these(&mut pages, 0, first), 3);
        assert_eq!(ids(&pages), ["mC", "mD", "mB", "z"]);
        // The rest of it comes with the next page, and the one on show is among
        // them.
        assert_eq!(before_these(&mut pages, 1, vec![part("mA", 2), message("b", 5, Some(MediaKind::Video))]), 3);
        assert_eq!(ids(&pages), ["b", "mC", "mA", "mD", "mB", "z"]);
        // One that is here already comes once more, and nothing else.
        assert_eq!(before_these(&mut pages, 3, vec![part("mA", 2)]), 3);
        assert_eq!(pages.len(), 6);
        // Without a number they stay as the service has them.
        let mut pages = vec![message("z", 20, Some(MediaKind::Image))];
        assert_eq!(before_these(&mut pages, 0, vec![part("c", 0), part("b", 0), part("a", 0)]), 3);
        assert_eq!(ids(&pages), ["a", "b", "c", "z"]);
    }

    #[test]
    fn a_better_copy_takes_the_place_of_the_plain_one() {
        let of = |path: Option<&str>, quality| Media { path: path.map(str::to_string), quality, ..Default::default() };
        let plain = of(Some("/plain"), MediaQuality::Standard);
        // Told of, and still on its way.
        assert!(!is_newer(&plain, &of(Some("/plain"), MediaQuality::Hd)));
        assert!(is_newer(&plain, &of(Some("/better"), MediaQuality::Hd)));
        // Deleted: what is on show stays.
        assert!(!is_newer(&plain, &of(None, MediaQuality::Hd)));
    }

    #[test]
    fn a_page_that_is_no_picture_any_more_goes_unless_it_is_on_show() {
        let mut pages = vec![message("a", 10, Some(MediaKind::Image)), message("b", 20, Some(MediaKind::Image))];
        assert_eq!(take_in(&mut pages, 1, &[message("a", 10, None)]), 0);
        assert_eq!(ids(&pages), ["b"]);
        assert_eq!(take_in(&mut pages, 0, &[message("b", 20, None)]), 0);
        assert_eq!(ids(&pages), ["b"]);
        assert!(is_page(&pages[0]));
    }
}
