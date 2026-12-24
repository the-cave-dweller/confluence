//! Which animated pictures play. A few at once, only those that can be seen,
//! and none while the window is hidden. A picture that does not play holds no
//! frames and no timer, so a chat full of stickers costs nothing. The decoding
//! is in `pictures.rs`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::motion::{self, MediaMotion};
use crate::pictures;

/// Playing at once. A decoded sticker takes up to 18 MB.
const CAP: usize = 3;
/// Turns a sticker gives after a tap.
const TURNS: u32 = 3;
/// Shortest time between two frames: 30 a second are enough.
const SHORTEST_MS: u32 = 33;
/// The user scrolling asks for a new look at most this often.
const LOOK_AGAIN: Duration = Duration::from_millis(120);

/// Frames of one sticker, each with how long it stays.
type Animation = Vec<(gdk::Texture, u32)>;
type Frames = Rc<Animation>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Among others, in a conversation or a grid.
    Listed,
    /// Opened by the user to look at: it goes first and counts as tapped.
    Opened,
}

struct Actor {
    picture: glib::WeakRef<gtk::Picture>,
    /// Shown over the picture while a tap would play it.
    mark: glib::WeakRef<gtk::Widget>,
    path: String,
    /// Longest side its frames are kept at.
    side: u32,
    role: Role,
    /// Turns left after a tap.
    turns: Cell<u32>,
    /// Its file turned out to have nothing to play, whatever its header says.
    still: Cell<bool>,
    playing: Cell<bool>,
    frames: RefCell<Option<Frames>>,
    /// The first frame, kept for when it is not to play any more.
    first: RefCell<Option<gdk::Texture>>,
    /// The frame on screen.
    index: Cell<usize>,
    timer: RefCell<Option<glib::SourceId>>,
}

#[derive(Default)]
struct Stage {
    actors: RefCell<Vec<Rc<Actor>>>,
    /// Frames in use, shared by the copies of one sticker.
    decoded: RefCell<HashMap<(String, u32), Weak<Animation>>>,
    asked: Cell<bool>,
    watching: Cell<bool>,
}

thread_local! {
    static STAGE: Stage = Stage::default();
}

/// Who plays: those that want to and can be seen, opened ones first, and
/// among the rest the last ones, which are the newest messages.
fn choose(actors: &[(Role, bool)], cap: usize) -> Vec<bool> {
    let mut out = vec![false; actors.len()];
    let mut left = cap;
    for role in [Role::Opened, Role::Listed] {
        for (i, (own, ready)) in actors.iter().enumerate().rev() {
            if left > 0 && *own == role && *ready {
                out[i] = true;
                left -= 1;
            }
        }
    }
    out
}

/// Whether a sticker is to play when it can be seen. `turns` are those left
/// after a tap.
fn wanted(media: MediaMotion, turns: u32, still: bool) -> bool {
    !still
        && match media {
            MediaMotion::Always => true,
            MediaMotion::Tap => turns > 0,
            MediaMotion::Never => false,
        }
}

/// Whether a tap would play it.
fn waits_for_tap(media: MediaMotion, turns: u32, still: bool) -> bool {
    !still && media == MediaMotion::Tap && turns == 0
}

/// The frame to show next and how long it stays, skipping those too short to
/// be seen. `delays` are those of the file.
fn advance(delays: &[u32], from: usize) -> (usize, u32) {
    let mut index = from;
    let mut time = 0;
    for _ in 0..delays.len() {
        index = (index + 1) % delays.len();
        // Browsers treat very short delays as a tenth of a second; so do we.
        time += if delays[index] < 20 { 100 } else { delays[index] };
        if time >= SHORTEST_MS {
            break;
        }
    }
    (index, time.max(SHORTEST_MS))
}

fn in_sight(picture: &gtk::Picture, role: Role) -> bool {
    if !picture.is_mapped() {
        return false;
    }
    if picture.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_suspended()) {
        return false;
    }
    // One opened by the user stands over everything. It hangs from a cell of
    // the grid all the same, and its place in there says nothing.
    if role == Role::Opened {
        return true;
    }
    // What is scrolled out of a view stays mapped: compare places.
    let Some(view) = picture.ancestor(gtk::ScrolledWindow::static_type()) else { return true };
    let Some(place) = picture.compute_bounds(&view) else { return false };
    let middle = place.y() + place.height() / 2.0;
    middle >= 0.0 && middle <= view.height() as f32
}

impl Actor {
    fn wants(&self) -> bool {
        wanted(motion::media(), self.turns.get(), self.still.get())
    }

    fn waits_for_tap(&self) -> bool {
        waits_for_tap(motion::media(), self.turns.get(), self.still.get())
    }

    fn stop(&self) {
        self.playing.set(false);
        if let Some(timer) = self.timer.borrow_mut().take() {
            timer.remove();
        }
        // The picture keeps the frame it shows; the others are let go.
        self.frames.borrow_mut().take();
    }

    /// Goes back to the first frame.
    fn rest(&self) {
        if self.index.replace(0) != 0
            && let (Some(first), Some(picture)) = (self.first.borrow().as_ref(), self.picture.upgrade())
        {
            picture.set_paintable(Some(first));
        }
    }

    fn start(self: &Rc<Self>) {
        if self.playing.replace(true) {
            return;
        }
        let key = (self.path.clone(), self.side);
        let ready = STAGE.with(|s| s.decoded.borrow().get(&key).and_then(Weak::upgrade));
        if let Some(frames) = ready {
            self.run(frames);
            return;
        }
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (file, side) = key.clone();
            let decoded = gio::spawn_blocking(move || pictures::decode_frames(&file, side)).await;
            let Some(this) = this.upgrade() else { return };
            let Some(decoded) = decoded.ok().flatten().filter(|frames| frames.len() > 1) else {
                // Its place goes to another one.
                this.still.set(true);
                this.stop();
                look();
                return;
            };
            if !this.playing.get() || this.frames.borrow().is_some() {
                return;
            }
            let frames: Frames = Rc::new(decoded.into_iter().map(pictures::frame_texture).collect());
            STAGE.with(|s| {
                let mut all = s.decoded.borrow_mut();
                all.retain(|_, f| f.strong_count() > 0);
                all.insert(key, Rc::downgrade(&frames));
            });
            this.run(frames);
        });
    }

    fn run(self: &Rc<Self>, frames: Frames) {
        self.index.set(self.index.get() % frames.len());
        self.first.replace(Some(frames[0].0.clone()));
        *self.frames.borrow_mut() = Some(frames);
        self.next();
    }

    fn next(self: &Rc<Self>) {
        let Some(frames) = self.frames.borrow().clone() else { return };
        let delays: Vec<u32> = frames.iter().map(|f| f.1).collect();
        let before = self.index.get();
        let (index, stays) = advance(&delays, before);
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(Duration::from_millis(stays as u64), move || {
            let Some(this) = weak.upgrade() else { return };
            // This one has fired; it must not be removed any more.
            this.timer.borrow_mut().take();
            let Some(picture) = this.picture.upgrade() else {
                this.stop();
                return;
            };
            if index < before && this.turns.get() > 0 {
                this.turns.set(this.turns.get() - 1);
                if !this.wants() {
                    this.stop();
                    look();
                    return;
                }
            }
            picture.set_paintable(Some(&frames[index].0));
            this.index.set(index);
            this.next();
        });
        *self.timer.borrow_mut() = Some(timer);
    }
}

/// Starts and stops what has to be. Cheap enough for every change.
fn look() {
    let actors = STAGE.with(|s| {
        s.actors.borrow_mut().retain(|a| {
            let alive = a.picture.upgrade().is_some();
            if !alive {
                a.stop();
            }
            alive
        });
        s.actors.borrow().clone()
    });
    let states: Vec<(Role, bool)> = actors
        .iter()
        .map(|a| (a.role, a.wants() && a.picture.upgrade().is_some_and(|p| in_sight(&p, a.role))))
        .collect();
    let chosen = choose(&states, CAP);
    // First make room, then fill it.
    for (actor, plays) in actors.iter().zip(&chosen) {
        if !plays && actor.playing.get() {
            actor.stop();
        }
    }
    for (actor, plays) in actors.iter().zip(&chosen) {
        if *plays {
            actor.start();
        } else if !actor.wants() {
            actor.rest();
        }
        if let Some(mark) = actor.mark.upgrade() {
            mark.set_visible(actor.waits_for_tap());
        }
    }
}

/// Something moved: a list was scrolled, a window hidden or shown again.
pub fn moved() {
    if STAGE.with(|s| s.actors.borrow().is_empty() || s.asked.replace(true)) {
        return;
    }
    glib::timeout_add_local_once(LOOK_AGAIN, || {
        STAGE.with(|s| s.asked.set(false));
        look();
    });
}

/// Has a picture that already shows its first frame play when it may.
pub fn animate(picture: &gtk::Picture, path: &str, role: Role) {
    animate_at(picture, path, role, pictures::FRAME_SIDE);
}

/// The same for one shown larger than a sticker, with frames up to `side`
/// pixels long.
pub fn animate_at(picture: &gtk::Picture, path: &str, role: Role, side: u32) {
    if !pictures::is_animated(path) {
        return;
    }
    if !STAGE.with(|s| s.watching.replace(true)) {
        motion::on_change(look);
    }
    let actor = Rc::new(Actor {
        picture: picture.downgrade(),
        mark: glib::WeakRef::new(),
        path: path.to_string(),
        side,
        role,
        turns: Cell::new(if role == Role::Opened { TURNS } else { 0 }),
        still: Cell::new(false),
        playing: Cell::new(false),
        frames: RefCell::new(None),
        first: RefCell::new(None),
        index: Cell::new(0),
        timer: RefCell::new(None),
    });
    STAGE.with(|s| s.actors.borrow_mut().push(actor));
    picture.connect_map(|_| moved());
    picture.connect_unmap(|_| moved());
    moved();
}

/// Shows `mark` over a picture given to `animate` while a tap would play it.
pub fn mark(picture: &gtk::Picture, mark: &impl IsA<gtk::Widget>) {
    let actor = find(picture);
    mark.set_visible(actor.as_ref().is_some_and(|a| a.waits_for_tap()));
    if let Some(actor) = actor {
        actor.mark.set(Some(mark.upcast_ref()));
    }
}

fn find(picture: &gtk::Picture) -> Option<Rc<Actor>> {
    STAGE.with(|s| s.actors.borrow().iter().find(|a| a.picture.upgrade().as_ref() == Some(picture)).cloned())
}

/// A tap on a picture. `true` when it was taken to play it, so nothing else
/// should happen; a second tap, or one with another setting, is not taken.
pub fn tapped(picture: &gtk::Picture) -> bool {
    let Some(actor) = find(picture).filter(|a| a.waits_for_tap()) else { return false };
    actor.turns.set(TURNS);
    look();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use Role::{Listed, Opened};

    #[test]
    fn the_newest_in_sight_play() {
        let all = [(Listed, true), (Listed, true), (Listed, false), (Listed, true), (Listed, true)];
        assert_eq!(choose(&all, 3), [false, true, false, true, true]);
        assert_eq!(choose(&all[..1], 3), [true]);
        assert_eq!(choose(&[], 3), Vec::<bool>::new());
    }

    #[test]
    fn an_opened_one_goes_first() {
        let all = [(Opened, true), (Listed, true), (Listed, true), (Listed, true)];
        assert_eq!(choose(&all, 3), [true, false, true, true]);
        assert_eq!(choose(&[(Opened, false), (Listed, true)], 1), [false, true]);
    }

    #[test]
    fn one_with_nothing_to_play_takes_no_place_and_no_tap() {
        use MediaMotion::{Always, Never, Tap};
        assert!(wanted(Always, 0, false) && wanted(Tap, 1, false));
        assert!(!wanted(Tap, 0, false) && !wanted(Never, 1, false));
        assert!(waits_for_tap(Tap, 0, false));
        assert!(!waits_for_tap(Tap, 1, false) && !waits_for_tap(Always, 0, false) && !waits_for_tap(Never, 0, false));
        for media in [Always, Tap, Never] {
            for turns in [0, TURNS] {
                assert!(!wanted(media, turns, true) && !waits_for_tap(media, turns, true));
            }
        }
    }

    #[test]
    fn frames_too_short_are_skipped() {
        assert_eq!(advance(&[40, 40, 40], 0), (1, 40));
        assert_eq!(advance(&[40, 40, 40], 2), (0, 40));
        // Zero means a tenth of a second.
        assert_eq!(advance(&[0, 0], 0), (1, 100));
        // At 50 a second every other one is shown.
        assert_eq!(advance(&[20, 20, 20, 20], 0), (2, 40));
    }
}
