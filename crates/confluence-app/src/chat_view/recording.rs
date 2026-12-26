//! Recording a voice message: while the microphone is held, or by itself once it
//! is locked. It can be paused and heard before it is sent, and what was recorded
//! waits when something else comes in between.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use confluence_core::ipc::{Request, feature};
use confluence_core::model::*;

use super::hold::{self, Hold, Records};
use super::{ChatView, composer, drafts, icon_button};
use crate::audio::{self, PlayState, Queue, Recorder, Recording, Track};
use crate::bubbles;
use crate::fit::{self, Fit, Size};
use crate::i18n::tr;
use crate::motion::{self, LiveBars};
use crate::seek_line::{SeekLine, Shape, Touch};

/// Longest voice message: at this length a recording stops by itself.
const LIMIT: Duration = Duration::from_secs(30 * 60);
/// How often the others are told that a voice message is being recorded: what
/// they show of it goes by itself after a few seconds.
const NOTICE: Duration = Duration::from_secs(4);
/// How often the time is told and a bar comes in.
const STEP: Duration = Duration::from_millis(100);
/// The bars: forty of them where there is room, a few on a small phone.
const LEAST: i32 = 18;
const MOST: i32 = 198;

fn bars_of(most: i32) -> Size {
    Size::Line { least: LEAST, most, height: 28 }
}

/// How wide the bars are in a row of this width, where the rest of it wants
/// this much: the words beside them are not to be cut for bars.
fn room_for_bars(row: i32, rest: i32) -> i32 {
    if row > 0 { (row - rest).clamp(LEAST, MOST) } else { MOST }
}

/// What the row shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Look {
    /// The finger holds the microphone.
    Held,
    /// It goes on without the finger.
    Runs,
    Paused,
    /// It is over, and waits to be sent.
    Kept,
}

/// What of the row is there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Parts {
    discard: bool,
    /// It can be heard, and its bars are those of all of it.
    heard: bool,
    /// The dot tells of a microphone that is open.
    dot: bool,
    /// How to throw it away with the finger.
    hint: bool,
    pause: bool,
    resume: bool,
}

impl Look {
    fn parts(self) -> Parts {
        let none = Parts { discard: false, heard: false, dot: false, hint: false, pause: false, resume: false };
        match self {
            Look::Held => Parts { dot: true, hint: true, ..none },
            Look::Runs => Parts { discard: true, dot: true, pause: true, ..none },
            Look::Paused => Parts { discard: true, heard: true, resume: true, ..none },
            Look::Kept => Parts { discard: true, heard: true, ..none },
        }
    }
}

pub(super) struct RecordRow {
    pub root: gtk::Box,
    pub discard: gtk::Button,
    /// Plays what was recorded so far.
    pub listen: gtk::Button,
    dot: gtk::Box,
    time: gtk::Label,
    /// The bars that come in, or those of all of it.
    bars: gtk::Stack,
    live: LiveBars,
    /// Holds those that come in.
    room: Fit,
    whole: adw::Bin,
    line: RefCell<Option<SeekLine>>,
    hint: gtk::Box,
    /// Pauses it, or has it go on.
    pub pause: gtk::Button,
    /// Over the button that is held, while a finger is on it.
    pub lock: gtk::Revealer,
    look: Cell<Option<Look>>,
    /// Counts the recordings, for what goes on while one lasts.
    turn: Cell<u32>,
    pub hold: Hold,
}

impl RecordRow {
    pub fn new() -> RecordRow {
        let button = |icon: &str, says: &str| {
            let button = icon_button(icon, says);
            composer::side(&button);
            // The keyboard of a phone does not come up for having touched it.
            button.set_focus_on_click(false);
            button
        };
        let discard = button("user-trash-symbolic", tr("Discard recording"));
        let listen = button("media-playback-start-symbolic", tr("Listen before sending"));
        let pause = button("media-playback-pause-symbolic", tr("Pause recording"));
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.set_valign(gtk::Align::Center);
        dot.add_css_class("recording-dot");
        let time = gtk::Label::new(None);
        time.set_width_chars(4);
        time.set_xalign(0.0);
        time.add_css_class("numeric");

        let live = LiveBars::new();
        let whole = adw::Bin::new();
        let bars = gtk::Stack::new();
        let room = Fit::new(&live.area, bars_of(MOST));
        bars.add_named(&room, Some("live"));
        bars.add_named(&whole, Some("whole"));
        bars.set_hhomogeneous(false);
        bars.set_hexpand(true);
        bars.set_halign(gtk::Align::Start);
        bars.set_valign(gtk::Align::Center);
        bars.add_css_class("record-bars");

        let slide = gtk::Label::new(Some(tr("Slide to cancel")));
        slide.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let hint = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        hint.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
        hint.append(&slide);
        hint.add_css_class("dim-label");
        hint.add_css_class("slide-hint");

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("record-row");
        for part in [discard.upcast_ref::<gtk::Widget>(), listen.upcast_ref(), dot.upcast_ref(), time.upcast_ref(), bars.upcast_ref(), hint.upcast_ref(), pause.upcast_ref()] {
            root.append(part);
        }

        // It stands over the messages, as wide as the composer under them.
        let says = gtk::Label::new(Some(tr("Slide up to lock")));
        says.set_ellipsize(gtk::pango::EllipsizeMode::End);
        says.add_css_class("caption");
        let sign = gtk::Image::from_icon_name("changes-prevent-symbolic");
        sign.add_css_class("lock-sign");
        let chip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        chip.set_halign(gtk::Align::End);
        chip.add_css_class("lock-chip");
        chip.append(&says);
        chip.append(&sign);
        let lock = gtk::Revealer::new();
        lock.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        lock.set_transition_duration(motion::QUICK);
        lock.set_child(Some(&chip));

        RecordRow {
            root,
            discard,
            listen,
            dot,
            time,
            bars,
            live,
            room,
            whole,
            line: RefCell::new(None),
            hint,
            pause,
            lock,
            look: Cell::new(None),
            turn: Cell::new(0),
            hold: Hold::default(),
        }
    }

    fn tell_time(&self, ms: u64) {
        self.time.set_text(&bubbles::duration(ms));
    }

    /// Shows a recording, or none any more. The row is this wide.
    fn show(&self, look: Option<Look>, width: i32) {
        self.look.set(look);
        let held = look == Some(Look::Held);
        if !held {
            self.lock.set_reveal_child(false);
        }
        let Some(look) = look else {
            self.live.stop();
            self.dot.remove_css_class("m-live");
            return;
        };
        let parts = look.parts();
        self.discard.set_visible(parts.discard);
        self.listen.set_visible(parts.heard);
        self.dot.set_visible(parts.dot);
        // Without a button there the row begins further in.
        self.dot.set_margin_start(if parts.discard { 0 } else { 14 });
        self.hint.set_visible(parts.hint);
        self.pause.set_visible(parts.pause || parts.resume);
        let (icon, says) = if parts.resume {
            ("audio-input-microphone-symbolic", tr("Resume recording"))
        } else {
            ("media-playback-pause-symbolic", tr("Pause recording"))
        };
        motion::swap_icon(&self.pause, icon);
        if parts.resume {
            self.pause.add_css_class("resume");
        } else {
            self.pause.remove_css_class("resume");
        }
        self.pause.set_tooltip_text(Some(says));
        self.bars.set_visible_child_name(if parts.heard { "whole" } else { "live" });
        self.room.set_size(bars_of(MOST));
        if held {
            let wants = self.root.measure(gtk::Orientation::Horizontal, -1).1;
            self.room.set_size(bars_of(room_for_bars(width, wants - MOST)));
        }
        if parts.dot {
            self.dot.add_css_class("m-live");
            self.live.go_on();
        } else {
            self.dot.remove_css_class("m-live");
            self.live.stop();
        }
    }

    /// The finger is this far to the right of where it was put down.
    pub fn slides(&self, x: f64) {
        self.hint.set_opacity(hold::hint(x));
    }

    /// What of it was heard so far.
    fn hears(&self, state: &PlayState, recorded_ms: u64) {
        let loaded = state.is_take();
        let playing = loaded && state.playing;
        motion::swap_icon(&self.listen, if playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        self.listen.set_tooltip_text(Some(if playing { tr("Pause") } else { tr("Listen before sending") }));
        self.tell_time(if loaded { state.position_ms } else { recorded_ms });
        if let Some(line) = self.line.borrow().as_ref() {
            if loaded {
                line.follow(state.playhead());
            } else {
                line.rest();
            }
        }
    }
}

impl Records for ChatView {
    fn start(&self) -> bool {
        self.start_recording()
    }

    fn send(&self) {
        self.stop_recording(true);
    }

    fn cancel(&self) {
        self.stop_recording(false);
        (self.toast)(tr("Recording cancelled").to_string());
    }

    fn lock(&self) {
        self.show_recording();
    }
}

impl ChatView {
    /// What a finger does on the button beside the entry, while that is the
    /// microphone. `holder` is around the button: it takes the press before the
    /// button does, and stays where it is while everything else changes.
    pub(super) fn listen_to_holding(&self, holder: &gtk::Box) {
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        // Where the finger was put down, on the window: the button may move
        // under it, when the keyboard of a phone goes.
        let from = std::rc::Rc::new(Cell::new(None));
        let place = |gesture: &gtk::GestureDrag| gesture.last_event(gesture.current_sequence().as_ref()).and_then(|event| event.position());
        let (weak, start) = (self.me.clone(), from.clone());
        drag.connect_drag_begin(move |gesture, _, _| {
            let Some(this) = weak.upgrade().filter(|this| this.is_microphone()) else {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            start.set(place(gesture));
            gesture.set_state(gtk::EventSequenceState::Claimed);
            this.record.slides(0.0);
            this.record.hold.press(gesture.current_event_time(), &*this);
        });
        let weak = self.me.clone();
        drag.connect_drag_update(move |gesture, x, y| {
            let Some(this) = weak.upgrade().filter(|this| this.record.hold.is_held()) else { return };
            let (x, y) = from.get().zip(place(gesture)).map_or((x, y), |((left, top), (at, down)): ((f64, f64), (f64, f64))| (at - left, down - top));
            this.record.slides(x);
            this.record.hold.moves(x, y, &*this);
        });
        // The end is told after this too.
        let weak = self.me.clone();
        drag.connect_cancel(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.record.hold.lose(&*this);
            }
        });
        let weak = self.me.clone();
        drag.connect_drag_end(move |gesture, _, _| {
            if let Some(this) = weak.upgrade() {
                this.record.hold.release(gesture.current_event_time(), &*this);
            }
        });
        holder.add_controller(drag);
    }

    pub(super) fn listen_to_recorder(&self) {
        let each = |button: &gtk::Button, f: fn(&ChatView)| {
            let weak = self.me.clone();
            button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            });
        };
        each(&self.record.discard, |this| {
            this.stop_recording(false);
        });
        each(&self.record.pause, ChatView::turn_recording);
        each(&self.record.listen, |this| this.hear(None));
        let weak = self.me.clone();
        self.player.listen(move |state| {
            let Some(this) = weak.upgrade() else { return false };
            if this.record.look.get().is_some_and(|look| look.parts().heard) {
                this.record.hears(state, this.recorded().map_or(0, |recorded| recorded.duration_ms));
            }
            true
        });
    }

    /// Whether the button beside the entry records.
    fn is_microphone(&self) -> bool {
        let st = self.state.borrow();
        let free = st.recorder.is_none() && st.unsent.is_none() && st.editing.is_none();
        drop(st);
        free && self.text().trim().is_empty()
    }

    /// What the recorder does now, if there is anything recorded.
    pub(super) fn recording_look(&self) -> Option<Look> {
        let st = self.state.borrow();
        match &st.recorder {
            Some(recorder) if recorder.is_paused() => Some(Look::Paused),
            Some(_) if self.record.hold.is_held() => Some(Look::Held),
            Some(_) => Some(Look::Runs),
            None => st.unsent.as_ref().map(|_| Look::Kept),
        }
    }

    /// Shows in the composer what there is of a recording, or the entry.
    pub(super) fn show_recording(&self) {
        let (look, before) = (self.recording_look(), self.record.look.get());
        if look.is_some_and(|look| look.parts().heard) && look != before {
            self.show_whole();
        }
        self.record.show(look, self.composer.width());
        self.dress_action();
        // From the entry, that goes out of sight, the keys would come to the
        // button that throws all of it away.
        let writes = self.entry.has_focus();
        if look.is_some() && before.is_none() && writes {
            self.action.grab_focus();
        }
        self.composer.set_visible_child_name(if look.is_some() { "record" } else { "text" });
    }

    /// What was recorded so far, while that can be heard.
    fn recorded(&self) -> Option<Recording> {
        let st = self.state.borrow();
        match (&st.recorder, &st.unsent) {
            (Some(recorder), _) => recorder.is_paused().then(|| recorder.so_far()),
            (None, Some(media)) => Some(Recording {
                path: media.path.clone().into(),
                duration_ms: media.duration_ms.unwrap_or(0),
                waveform: media.waveform.clone(),
            }),
            (None, None) => None,
        }
    }

    /// Has the bars be those of all that was recorded, to go to any part of it.
    fn show_whole(&self) {
        let Some(recorded) = self.recorded() else { return };
        self.record.tell_time(recorded.duration_ms);
        let line = SeekLine::new(Shape::Bars(recorded.waveform));
        line.set_active(true);
        let weak = self.me.clone();
        line.on_seek(move |to, touch| {
            let Some(this) = weak.upgrade() else { return };
            if this.player.state().is_take() {
                this.player.seek(to, touch == Touch::Drags);
            } else if touch == Touch::Lets {
                this.hear(Some(to));
            }
        });
        self.record.whole.set_child(Some(&Fit::new(&line.area, bars_of(MOST))));
        self.record.line.replace(Some(line));
        self.record.hears(&self.player.state(), recorded.duration_ms);
    }

    /// Plays what was recorded so far, from a part of its length, or stops
    /// there and goes on.
    fn hear(&self, from: Option<f64>) {
        if from.is_none() && self.player.state().is_take() {
            return self.player.toggle();
        }
        let Some(recorded) = self.recorded() else { return };
        self.player.play(Track::take(&recorded.path, recorded.duration_ms), Queue::default(), from.unwrap_or(0.0));
    }

    /// What was recorded is not on screen any more, or goes on.
    pub(super) fn stop_hearing(&self) {
        if self.player.state().is_take() {
            self.player.stop();
        }
    }

    /// Starts one. Returns whether it records.
    pub(super) fn start_recording(&self) -> bool {
        let Some((account, _)) = self.key() else { return false };
        {
            let st = self.state.borrow();
            if st.recorder.is_some() || st.unsent.is_some() {
                return false;
            }
        }
        if !audio::can_record() {
            (self.toast)(tr("Voice messages need the GStreamer Opus plugin (gstreamer1.0-plugins-base).").to_string());
            return false;
        }
        // Playback would leak into the recording.
        self.player.pause();
        match Recorder::start(&account) {
            Ok(recorder) => {
                self.state.borrow_mut().recorder = Some(recorder);
                self.record.tell_time(0);
                self.record.live.start();
                self.show_recording();
                self.tell_recording();
                self.follow_recording();
                true
            }
            Err(e) => {
                log::warn!("[audio] recording: {e:#}");
                (self.toast)(tr("Could not record audio").to_string());
                false
            }
        }
    }

    /// Tells how long it is and how loud, for as long as it lasts.
    fn follow_recording(&self) {
        let turn = self.record.turn.get().wrapping_add(1);
        self.record.turn.set(turn);
        let weak = self.me.clone();
        glib::timeout_add_local(STEP, move || {
            let Some(this) = weak.upgrade().filter(|this| this.record.turn.get() == turn) else { return glib::ControlFlow::Break };
            let shown = this.state.borrow().recorder.as_ref().map(|r| (r.elapsed(), r.level(), r.is_paused()));
            let Some((elapsed, level, paused)) = shown else { return glib::ControlFlow::Break };
            if paused {
                return glib::ControlFlow::Continue;
            }
            if elapsed >= LIMIT {
                this.finish_recording();
                return glib::ControlFlow::Break;
            }
            this.record.tell_time(elapsed.as_millis() as u64);
            this.record.live.push(level);
            this.tell_recording();
            // Not for a tap, which locks it by itself.
            if this.record.hold.is_held() && elapsed.as_millis() >= u128::from(hold::TAP) {
                this.record.lock.set_reveal_child(true);
            }
            glib::ControlFlow::Continue
        });
    }

    /// Pauses the recording, or has it go on.
    fn turn_recording(&self) {
        let paused = self.recording_look() == Some(Look::Paused);
        if paused {
            self.stop_hearing();
            self.player.pause();
        }
        let turned = {
            let mut st = self.state.borrow_mut();
            let Some(recorder) = st.recorder.as_mut() else { return };
            if paused { recorder.resume() } else { recorder.pause() }
        };
        if let Err(e) = turned {
            log::warn!("[audio] recording: {e:#}");
            (self.toast)(tr("Could not record audio").to_string());
        }
        // The microphone is closed while it rests.
        if paused { self.tell_recording() } else { self.end_recording_notice() }
        self.show_recording();
    }

    /// Tells the others in the chat, every few seconds, that a voice message
    /// is being recorded, where the network has that.
    fn tell_recording(&self) {
        let Some((account, chat)) = self.key() else { return };
        if !self.client.has(feature::RECORDING) || !self.features(&account).recording {
            return;
        }
        {
            let mut st = self.state.borrow_mut();
            if st.recording_told.as_ref().is_some_and(|(_, at)| at.elapsed() < NOTICE) {
                return;
            }
            st.recording_told = Some(((account.clone(), chat.clone()), Instant::now()));
        }
        self.client.send(Request::Typing { account, chat, active: true, voice: true });
    }

    fn end_recording_notice(&self) {
        let told = self.state.borrow_mut().recording_told.take();
        if let Some(((account, chat), _)) = told {
            self.client.send(Request::Typing { account, chat, active: false, voice: true });
        }
    }

    /// Ends a recording under way and keeps it in the recorder row, one that
    /// rests as well. Called when the conversation is left or goes out of sight,
    /// when a call takes the microphone and at the longest length: nothing keeps
    /// recording unseen or without end, and nothing recorded is lost either.
    pub fn finish_recording(&self) {
        self.stop_hearing();
        self.record.hold.forget();
        let Some(recorder) = self.state.borrow_mut().recorder.take() else { return };
        self.end_recording_notice();
        match recorder.finish() {
            Ok(Some(recording)) => return self.hold_recording(voice(recording)),
            Ok(None) => self.too_short(),
            Err(e) => log::warn!("[audio] recording: {e:#}"),
        }
        self.show_recording();
    }

    fn too_short(&self) {
        (self.toast)(tr("Recording too short").to_string());
    }

    /// Keeps a finished recording in the recorder row, where it can be heard,
    /// sent or discarded.
    pub(super) fn hold_recording(&self, media: OutgoingMedia) {
        self.state.borrow_mut().unsent = Some(media);
        // Its bars, also after those of another one.
        self.record.look.set(None);
        self.show_recording();
        self.note_draft();
    }

    /// Ends the recording, sending it or throwing it away. The same goes
    /// for a finished one that waits in the recorder row.
    pub(super) fn stop_recording(&self, send: bool) {
        self.stop_hearing();
        self.record.hold.forget();
        let (recorder, unsent) = {
            let mut st = self.state.borrow_mut();
            (st.recorder.take(), st.unsent.take())
        };
        self.end_recording_notice();
        self.show_recording();
        // Where there are keys, they go on where they were.
        if fit::is_wide() {
            self.go_to_entry();
        }
        if let Some(media) = unsent {
            self.note_draft();
            if send {
                self.send_voice(media);
            } else {
                drafts::throw_away(&media);
            }
        }
        let Some(recorder) = recorder else { return };
        if !send {
            recorder.cancel();
            return;
        }
        match recorder.finish() {
            Ok(Some(recording)) => self.send_voice(voice(recording)),
            Ok(None) => self.too_short(),
            Err(e) => {
                log::warn!("[audio] recording: {e:#}");
                (self.toast)(tr("Could not record audio").to_string());
            }
        }
    }
}

/// A finished recording as the voice message to send.
fn voice(recording: Recording) -> OutgoingMedia {
    OutgoingMedia {
        kind: MediaKind::Voice,
        path: recording.path.to_string_lossy().into_owned(),
        mime: Some("audio/ogg; codecs=opus".into()),
        caption: None,
        duration_ms: Some(recording.duration_ms),
        waveform: recording.waveform,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_offers_what_can_be_done_then() {
        for look in [Look::Held, Look::Runs, Look::Paused, Look::Kept] {
            let parts = look.parts();
            // The dot is there for as long as the microphone is open, and only
            // what rests can be heard.
            assert_eq!(parts.dot, matches!(look, Look::Held | Look::Runs), "{look:?}");
            assert_ne!(parts.dot, parts.heard, "{look:?}");
            // While a finger holds it there is no other one to touch a button.
            assert_eq!(parts.hint, look == Look::Held);
            assert_eq!(parts.discard, look != Look::Held);
            assert!(look != Look::Held || !(parts.pause || parts.resume));
            assert!(!(parts.pause && parts.resume));
        }
        assert!(Look::Runs.parts().pause && Look::Paused.parts().resume);
        // One that is over does not go on.
        assert!(!Look::Kept.parts().resume);
    }

    #[test]
    fn the_bars_give_way_to_the_words_beside_them() {
        assert_eq!([600, 442, 400, 300, 200].map(|row| room_for_bars(row, 244)), [198, 198, 156, 56, 18]);
        // Before it is on screen nothing is known.
        assert_eq!(room_for_bars(0, 244), 198);
    }
}
