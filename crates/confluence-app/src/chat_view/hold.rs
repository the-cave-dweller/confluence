//! The finger on the microphone, or the button of a mouse: a recording lasts for
//! as long as it is held, and goes on by itself once it is locked. Nothing here
//! knows of widgets, nor of what it records with.

use std::cell::Cell;

/// A press shorter than this, in milliseconds, is a tap.
pub const TAP: u32 = 300;
/// How far the finger goes to the left for the recording to be thrown away, and
/// up for it to go on without the finger.
pub const TO_CANCEL: f64 = 100.0;
pub const TO_LOCK: f64 = 64.0;

/// What the finger does with a recording.
pub trait Records {
    /// Returns whether there is one now.
    fn start(&self) -> bool;
    fn send(&self);
    fn cancel(&self);
    /// It goes on without the finger.
    fn lock(&self);
}

/// Whether a finger holds the recording, and since when, in the milliseconds
/// that the events tell. Those go around once in some weeks.
#[derive(Default)]
pub struct Hold(Cell<Option<u32>>);

impl Hold {
    pub fn press(&self, at: u32, recorder: &impl Records) {
        // Known before it starts, which shows it.
        self.0.set(Some(at));
        if !recorder.start() {
            self.forget();
        }
    }

    /// The finger is so far from where it was put down: to the right, and down.
    pub fn moves(&self, x: f64, y: f64, recorder: &impl Records) {
        if !self.is_held() {
            return;
        }
        if -x >= TO_CANCEL {
            self.forget();
            recorder.cancel();
        } else if -y >= TO_LOCK {
            self.forget();
            recorder.lock();
        }
    }

    pub fn release(&self, at: u32, recorder: &impl Records) {
        let Some(since) = self.0.take() else { return };
        if at.wrapping_sub(since) < TAP { recorder.lock() } else { recorder.send() }
    }

    /// Something else took the finger away. What was recorded is not lost, nor
    /// sent without having been let go of.
    pub fn lose(&self, recorder: &impl Records) {
        if self.0.take().is_some() {
            recorder.lock();
        }
    }

    /// What the finger does from here on is no matter of the recording.
    pub fn forget(&self) {
        self.0.set(None);
    }

    pub fn is_held(&self) -> bool {
        self.0.get().is_some()
    }
}

/// How much of the hint about sliding is seen while the finger is this far to
/// the right of where it was put down.
pub fn hint(x: f64) -> f64 {
    (1.0 + x / TO_CANCEL).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Notes what is asked of it.
    #[derive(Default)]
    struct Noted {
        fails: bool,
        asked: RefCell<Vec<&'static str>>,
    }

    impl Noted {
        fn note(&self, what: &'static str) {
            self.asked.borrow_mut().push(what);
        }

        fn asked(&self) -> Vec<&'static str> {
            self.asked.borrow().clone()
        }
    }

    impl Records for Noted {
        fn start(&self) -> bool {
            self.note("start");
            !self.fails
        }

        fn send(&self) {
            self.note("send");
        }

        fn cancel(&self) {
            self.note("cancel");
        }

        fn lock(&self) {
            self.note("lock");
        }
    }

    #[test]
    fn it_records_while_it_is_held_and_sends_when_it_is_let_go() {
        let (hold, recorder) = (Hold::default(), Noted::default());
        hold.press(1000, &recorder);
        assert!(hold.is_held());
        // Not far enough for anything.
        for (x, y) in [(-99.0, 0.0), (0.0, -63.0), (-99.0, -63.0), (150.0, 90.0), (0.0, 0.0)] {
            hold.moves(x, y, &recorder);
        }
        assert_eq!(recorder.asked(), ["start"]);
        hold.release(1000 + TAP, &recorder);
        assert_eq!(recorder.asked(), ["start", "send"]);
        // It is over.
        hold.moves(-200.0, -200.0, &recorder);
        hold.release(9000, &recorder);
        hold.lose(&recorder);
        assert!(!hold.is_held());
        assert_eq!(recorder.asked(), ["start", "send"]);
    }

    #[test]
    fn to_the_left_throws_it_away() {
        let (hold, recorder) = (Hold::default(), Noted::default());
        hold.press(1000, &recorder);
        hold.moves(-60.0, 0.0, &recorder);
        hold.moves(-100.0, -10.0, &recorder);
        assert!(!hold.is_held());
        // The finger is still down, and may come back or go up.
        hold.moves(0.0, 0.0, &recorder);
        hold.moves(0.0, -90.0, &recorder);
        hold.release(5000, &recorder);
        assert_eq!(recorder.asked(), ["start", "cancel"]);
        // As soon as it is, however short the press was.
        hold.press(6000, &recorder);
        hold.moves(-130.0, -80.0, &recorder);
        hold.release(6100, &recorder);
        assert_eq!(recorder.asked()[2..], ["start", "cancel"]);
    }

    #[test]
    fn up_has_it_go_on_without_the_finger() {
        let (hold, recorder) = (Hold::default(), Noted::default());
        hold.press(1000, &recorder);
        hold.moves(-50.0, -64.0, &recorder);
        assert!(!hold.is_held());
        // Neither letting go nor sliding ends it now.
        hold.moves(-300.0, -64.0, &recorder);
        hold.release(5000, &recorder);
        assert_eq!(recorder.asked(), ["start", "lock"]);
    }

    #[test]
    fn a_tap_locks_it() {
        let (hold, recorder) = (Hold::default(), Noted::default());
        hold.press(1000, &recorder);
        hold.release(1000 + TAP - 1, &recorder);
        assert_eq!(recorder.asked(), ["start", "lock"]);
        // Also while the clock of the events goes around.
        hold.press(u32::MAX - 100, &recorder);
        hold.release(150, &recorder);
        hold.press(u32::MAX - 100, &recorder);
        hold.release(400, &recorder);
        assert_eq!(recorder.asked()[2..], ["start", "lock", "start", "send"]);
    }

    #[test]
    fn a_finger_that_is_taken_away_loses_nothing() {
        let (hold, recorder) = (Hold::default(), Noted::default());
        hold.press(1000, &recorder);
        hold.lose(&recorder);
        // The end is told as well.
        hold.release(4000, &recorder);
        assert_eq!(recorder.asked(), ["start", "lock"]);
        // One that ended by itself, for a call, is not asked anything more.
        hold.press(5000, &recorder);
        hold.forget();
        hold.release(9000, &recorder);
        assert_eq!(recorder.asked()[2..], ["start"]);
    }

    #[test]
    fn what_does_not_start_is_not_held() {
        let (hold, recorder) = (Hold::default(), Noted { fails: true, ..Default::default() });
        hold.press(1000, &recorder);
        assert!(!hold.is_held());
        hold.moves(-200.0, 0.0, &recorder);
        hold.release(5000, &recorder);
        assert_eq!(recorder.asked(), ["start"]);
    }

    #[test]
    fn the_hint_goes_with_the_finger() {
        assert_eq!([0.0, -25.0, -50.0, -100.0, -140.0, 30.0].map(hint), [1.0, 0.75, 0.5, 0.0, 0.0, 1.0]);
    }
}
