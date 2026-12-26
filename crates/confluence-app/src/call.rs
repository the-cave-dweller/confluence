//! A call as this program follows it: its screen, the bar that stands for it,
//! and the camera. The daemon owns the call and its audio; video goes through
//! `crate::video`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, glib};
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::*;

use crate::bubbles;
use crate::call_view::{Bar, Look, Phase, View};
use crate::cameras::{self, Camera, Facing, Watch};
use crate::client::Client;
use crate::explain::explain;
use crate::i18n::tr;
use crate::speaker::Speaker;
use crate::toasts::{self, Toast};
use crate::video::{Shot, Told, VideoLink};
use crate::{fit, sheet};

/// How long a call may be about to begin before it can be placed again.
const STUCK: Duration = Duration::from_secs(8);
/// How long the screen says why a call ended.
const SAID: Duration = Duration::from_secs(3);
/// How long another camera has to take the place of one that stopped. The
/// system may tell a little later that this one was taken away.
const REPLACED: Duration = Duration::from_secs(1);

/// What the call itself does not say of who it is with.
#[derive(Default)]
pub struct About {
    /// The file with their picture.
    pub face: Option<String>,
    /// The icon and the name of the network.
    pub network: Option<(&'static str, String)>,
}

/// How far a call on screen has come.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Going,
    /// The user wants to place it again: it was hung up for that and is about
    /// to end.
    Repeating,
    /// It ended, and the next one was asked for.
    Placing,
    /// The screen says why it ended.
    Over,
}

/// A camera that is being changed for another one.
struct Change {
    ticket: u64,
    shot: Shot,
}

/// The camera of a call.
#[derive(Default)]
struct Sight {
    /// The cameras there are, while the screen is there.
    watch: Option<Watch>,
    /// The one of this call, by its id. The settings say it until there is
    /// one.
    chosen: Option<String>,
    open: Option<Shot>,
    changing: Option<Change>,
    /// Did not start: it is not tried again by itself.
    failed: Option<Shot>,
    /// The user was told that there is none.
    none: bool,
}

/// A call that was hung up while it was being placed: the service had not told
/// of it yet, and it ends as soon as it does.
struct Unwanted {
    /// The screen it was asked for from.
    serial: u64,
    account: String,
    chat: String,
    /// The one it was to come after, which is over.
    before: String,
    /// Which one it is, once that is known.
    call: Option<String>,
}

impl Unwanted {
    fn is(&self, call: &CallInfo) -> bool {
        match &self.call {
            Some(id) => *id == call.id,
            None => {
                let there = call.account == self.account && call.chat == self.chat;
                there && call.outgoing && call.id != self.before
            }
        }
    }
}

struct Active {
    /// Tells this screen from the ones before.
    serial: u64,
    info: CallInfo,
    about: About,
    step: Step,
    view: Rc<View>,
    toast: Toast,
    /// The user is elsewhere, and the bar stands for the screen.
    left: bool,
    /// The camera was turned off for that, and comes back with the screen.
    resting: bool,
    connecting: Option<Instant>,
    speaker: Option<Speaker>,
    video: Option<VideoLink>,
    sight: Sight,
}

impl Active {
    fn phase(&self) -> Phase {
        match self.step {
            Step::Over => Phase::Over,
            Step::Going if self.info.state == CallState::Ringing => Phase::Ringing,
            _ => Phase::Going,
        }
    }

    /// Whether another call may have the screen.
    fn is_free(&self) -> bool {
        matches!(self.step, Step::Placing | Step::Over)
    }

    fn cameras(&self) -> Vec<Camera> {
        self.sight.watch.as_ref().map(Watch::cameras).unwrap_or_default()
    }

    /// The camera in use, or the one that is about to be.
    fn shot(&self) -> Option<&Shot> {
        self.sight.changing.as_ref().map(|change| &change.shot).or(self.sight.open.as_ref())
    }

    fn look(&self, now: Instant) -> Look {
        let info = &self.info;
        let rings = matches!(info.state, CallState::Ringing | CallState::Dialing);
        let status = match self.step {
            Step::Going => state_text(info, glib::real_time() / 1000),
            Step::Repeating | Step::Placing => tr("Calling…").to_string(),
            Step::Over => end_text(info).to_string(),
        };
        let several = info.video && self.cameras().len() > 1;
        Look {
            phase: self.phase(),
            name: info.peer_name.clone(),
            face: self.about.face.clone(),
            network: self.about.network.clone(),
            status,
            pulses: rings && self.step == Step::Going,
            muted: info.muted,
            camera: info.video.then_some(info.camera_on),
            flip: several.then(|| info.camera_on && self.video.is_some() && self.sight.changing.is_none()),
            speaker: self.speaker.as_ref().and_then(Speaker::is_on),
            live: self.step == Step::Going,
            again: match self.step {
                Step::Going => may_call_again(info, self.connecting, now),
                Step::Over => end_of(info) == End::Stays,
                Step::Repeating | Step::Placing => false,
            },
            pictures: self.sight.open.is_some() || (self.video.is_some() && self.view.remote.paintable().is_some()),
            own: self.sight.open.is_some(),
        }
    }
}

pub struct CallScreen {
    client: Client,
    toast: Toast,
    /// For what is no news to the user: gone sooner.
    brief: Toast,
    /// What stands for a call whose screen is not there.
    pub bar: Bar,
    active: RefCell<Option<Active>>,
    /// Calls that came during the one on screen. They have none, and are not
    /// declined either: they go on ringing on the user's other devices.
    waiting: RefCell<Vec<CallInfo>>,
    unwanted: RefCell<Vec<Unwanted>>,
    window: glib::WeakRef<adw::ApplicationWindow>,
    #[allow(clippy::type_complexity)]
    about: RefCell<Option<Box<dyn Fn(&CallInfo) -> About>>>,
    settings: RefCell<CallSettings>,
    /// Quarter turns the user gave here that the service has not told yet.
    turned: RefCell<BTreeMap<String, u8>>,
    /// The camera used last of those that face away from the user.
    back: RefCell<Option<String>>,
    /// The menu of the cameras, while it is open.
    menu: RefCell<Option<glib::WeakRef<gtk::Box>>>,
    serial: Cell<u64>,
    me: Weak<CallScreen>,
}

/// Whether the call on screen, if any, is one the daemon still has going.
fn still_there(current: Option<&str>, calls: &[CallInfo]) -> bool {
    current.is_none_or(|id| calls.iter().any(|c| c.id == id && !matches!(c.state, CallState::Ended { .. })))
}

/// What becomes of the screen of a call that ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum End {
    /// Somebody hung up, which is nothing to wonder about: it goes at once.
    Gone,
    /// It says why for a moment.
    Passes,
    /// It offers to call again, until the user is done with it.
    Stays,
}

/// Why a call ended, in the words of the service.
fn reason(call: &CallInfo) -> &str {
    match (&call.ended, &call.state) {
        (Some(reason), _) => reason,
        (None, CallState::Ended { reason }) => reason,
        _ => "",
    }
}

fn end_of(call: &CallInfo) -> End {
    match reason(call) {
        "connection_lost" if call.participants.is_empty() => End::Stays,
        // It was the user who declined it, here or somewhere else.
        "declined" if !call.outgoing => End::Gone,
        "busy" | "missed" | "declined" | "connection_lost" | "failed" | "elsewhere" | "no_audio" => End::Passes,
        _ => End::Gone,
    }
}

/// Why a call ended, for the user.
fn end_text(call: &CallInfo) -> &'static str {
    match reason(call) {
        "busy" => tr("Busy"),
        "missed" if call.outgoing => tr("No answer"),
        "missed" if call.video => tr("Missed video call"),
        "missed" => tr("Missed call"),
        "declined" => tr("Declined"),
        "connection_lost" => tr("Connection lost"),
        "failed" => tr("The call failed"),
        "elsewhere" => tr("Answered on another device"),
        "no_audio" => tr("Could not use the microphone or the speaker"),
        _ => tr("Call ended"),
    }
}

/// What the line under the name says at a time, in milliseconds since 1970.
fn state_text(call: &CallInfo, now: Timestamp) -> String {
    match call.state {
        CallState::Ringing if call.video => tr("Incoming video call").to_string(),
        CallState::Ringing => tr("Incoming call").to_string(),
        CallState::Dialing => tr("Calling…").to_string(),
        CallState::Connecting => tr("Connecting…").to_string(),
        CallState::Active if call.reconnecting => tr("Reconnecting…").to_string(),
        CallState::Active if call.started_ts > 0 => bubbles::duration((now - call.started_ts).max(0) as u64),
        CallState::Active => String::new(),
        CallState::Ended { .. } => end_text(call).to_string(),
    }
}

/// Whether a call can be placed once more instead of waited for: one between
/// two that the user placed and that has been connecting for too long.
fn may_call_again(call: &CallInfo, connecting: Option<Instant>, now: Instant) -> bool {
    let waits = call.outgoing && call.participants.is_empty() && call.state == CallState::Connecting;
    waits && connecting.is_some_and(|since| now.saturating_duration_since(since) >= STUCK)
}

/// Whether the screen of a call stays when its chat is asked for. `raises`: the
/// service has its own way to bring the window up for a call, so that whoever
/// asks for the chat wants the chat.
fn stays(phase: Phase, left: bool, raises: bool) -> bool {
    !left && (phase == Phase::Ringing || (phase == Phase::Going && !raises))
}

/// Has a long press and the other button of a mouse do something, and not
/// what a tap does.
fn on_held(button: &gtk::Button, f: impl Fn() + 'static) {
    let f = Rc::new(f);
    let long_press = gtk::GestureLongPress::new();
    long_press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let held = f.clone();
    long_press.connect_pressed(move |gesture, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        held();
    });
    button.add_controller(long_press);
    let right_click = gtk::GestureClick::new();
    right_click.set_button(gdk::BUTTON_SECONDARY);
    right_click.connect_pressed(move |gesture, _, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        f();
    });
    button.add_controller(right_click);
}

impl CallScreen {
    pub fn new(client: Client, toast: Toast, brief: Toast) -> Rc<CallScreen> {
        let this = Rc::new_cyclic(|me| CallScreen {
            client,
            toast,
            brief,
            bar: Bar::new(),
            active: RefCell::default(),
            waiting: RefCell::default(),
            unwanted: RefCell::default(),
            window: glib::WeakRef::new(),
            about: RefCell::default(),
            settings: RefCell::default(),
            turned: RefCell::default(),
            back: RefCell::default(),
            menu: RefCell::default(),
            serial: Cell::new(0),
            me: me.clone(),
        });
        this.on(&this.bar.back, CallScreen::come_back);
        this.on(&this.bar.mute, CallScreen::mute);
        this.on(&this.bar.hangup, CallScreen::hang_up);
        this
    }

    fn on(&self, button: &gtk::Button, f: fn(&CallScreen)) {
        let weak = self.me.clone();
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                f(&this);
            }
        });
    }

    /// Sets who knows more of who a call is with.
    pub fn on_about(&self, about: impl Fn(&CallInfo) -> About + 'static) {
        *self.about.borrow_mut() = Some(Box::new(about));
    }

    /// What the service told of the settings of calls.
    pub fn settings(&self, settings: &CallSettings) {
        self.turned.borrow_mut().retain(|camera, turns| cameras::turns(settings, camera) != *turns);
        *self.settings.borrow_mut() = settings.clone();
        self.aim();
        self.show();
    }

    // ------------------------------------------------------------ the call

    /// The call on screen, and where to tell what becomes of it.
    fn current(&self) -> Option<(CallInfo, Toast)> {
        self.active.borrow().as_ref().map(|a| (a.info.clone(), a.toast.clone()))
    }

    fn act(&self, account: &str, action: CallAction) {
        let toast = self.current().map_or_else(|| self.toast.clone(), |(_, toast)| toast);
        let (client, account) = (self.client.clone(), account.to_string());
        glib::spawn_future_local(async move {
            if let Err(e) = client.request(Request::Call { account, action }).await {
                toast(explain(&e, "Could not change the call"));
            }
        });
    }

    /// The call on screen, while there is something to change about it: not
    /// when it is over, nor when it is about to be placed again.
    fn going(&self) -> Option<CallInfo> {
        self.active.borrow().as_ref().filter(|a| a.step == Step::Going).map(|a| a.info.clone())
    }

    /// Whether the screen of a call stays when this chat is asked for: it is
    /// with that chat and still rings. An older service asks for the chat to
    /// bring the window up for a call, also once it was answered.
    pub fn stays_for(&self, account: &str, chat: &str) -> bool {
        let raises = self.client.has(feature::SWITCHES);
        let active = self.active.borrow();
        let Some(a) = active.as_ref().filter(|a| a.info.account == account && a.info.chat == chat) else { return false };
        stays(a.phase(), a.left, raises)
    }

    /// Whether a call is about to take the microphone and the screen: it is
    /// new, or it begins now.
    pub fn takes(&self, call: &CallInfo) -> bool {
        if matches!(call.state, CallState::Ended { .. }) {
            return false;
        }
        let unwanted = self.unwanted.borrow().iter().any(|one| one.is(call));
        match self.active.borrow().as_ref() {
            Some(a) if a.info.id == call.id => call.state == CallState::Active && a.info.state != CallState::Active,
            Some(a) => a.is_free() && !unwanted,
            None => !unwanted,
        }
    }

    /// Takes everything away, whatever the state of the calls.
    pub fn close(&self) {
        self.waiting.borrow_mut().clear();
        // Those that are still being placed are forgotten with their answer.
        self.unwanted.borrow_mut().retain(|one| one.call.is_none());
        self.take_away();
    }

    /// Takes the screen away. Returns whether there was one.
    fn take_away(&self) -> bool {
        let Some(active) = self.active.borrow_mut().take() else { return false };
        self.dismiss_menu();
        active.view.dialog.force_close();
        self.bar.show(None);
        true
    }

    /// Goes on to a call that came during the one that is over, if it still
    /// waits for an answer.
    fn next(&self) {
        let next = {
            let mut waiting = self.waiting.borrow_mut();
            (!waiting.is_empty()).then(|| waiting.remove(0))
        };
        if let Some(call) = next {
            self.open(call);
        }
    }

    /// Applies the calls the daemon has, all of them, after it was out of
    /// reach. A call on screen that is not among them ended meanwhile, and
    /// nothing else will ever say so.
    pub fn replace(&self, window: &adw::ApplicationWindow, calls: Vec<CallInfo>) {
        let current = self.active.borrow().as_ref().filter(|a| !a.is_free()).map(|a| a.info.id.clone());
        if !still_there(current.as_deref(), &calls) && self.take_away() {
            (self.brief)(tr("Call ended").to_string());
        }
        self.waiting.borrow_mut().clear();
        for call in calls {
            self.update(window, call);
        }
    }

    /// Applies a call's new state, opening or closing the screen as needed.
    /// A window that is out of sight stays there: it is the service that
    /// brings it to the front, when calls are to notify.
    pub fn update(&self, window: &adw::ApplicationWindow, call: CallInfo) {
        self.window.set(Some(window));
        let current = self.active.borrow().as_ref().map(|a| (a.info.id == call.id, a.is_free()));
        match current {
            Some((true, _)) => return self.news(call),
            _ if self.give_up(&call) => return,
            Some((false, true)) | None if !matches!(call.state, CallState::Ended { .. }) => return self.open(call),
            _ => {}
        }
        let mut waiting = self.waiting.borrow_mut();
        waiting.retain(|other| other.id != call.id);
        if !matches!(call.state, CallState::Ended { .. }) {
            log::info!("[call] another one waits");
            waiting.push(call);
        }
    }

    /// Gives a call the screen: a new one, or that of a call that is over.
    fn open(&self, call: CallInfo) {
        let Some(window) = self.window.upgrade() else { return };
        let serial = self.serial.get() + 1;
        self.serial.set(serial);
        let before = self.active.borrow_mut().take();
        // One that rings is answered on its screen.
        let left = before.as_ref().is_some_and(|before| before.left && call.state != CallState::Ringing);
        let there = before.as_ref().is_some_and(|before| !before.left);
        let view = before.map_or_else(|| self.build(), |before| before.view);
        if !there && !left {
            view.dialog.present(Some(&window));
        }
        // Nothing of the one before.
        view.remote.set_paintable(gdk::Paintable::NONE);
        let about = self.about.borrow().as_ref().map(|about| about(&call)).unwrap_or_default();
        let toast = toasts::over(&view.toasts, toasts::USUAL, self.toast.clone());
        *self.active.borrow_mut() = Some(Active {
            serial,
            info: call.clone(),
            about,
            step: Step::Going,
            view: view.clone(),
            toast,
            left,
            resting: false,
            connecting: None,
            speaker: None,
            video: None,
            sight: Sight::default(),
        });
        self.look_for_speaker(serial);
        // Counts the call's length, and how long it is about to begin.
        let weak = self.me.clone();
        glib::timeout_add_local(Duration::from_millis(500), move || match weak.upgrade() {
            Some(this) if this.is_on(serial) => {
                this.show();
                glib::ControlFlow::Continue
            }
            _ => glib::ControlFlow::Break,
        });
        self.news(call);
    }

    fn build(&self) -> Rc<View> {
        let view = Rc::new(View::new());
        self.on(&view.leave, CallScreen::leave);
        self.on(&view.mute, CallScreen::mute);
        self.on(&view.camera, CallScreen::toggle_camera);
        self.on(&view.flip, CallScreen::flip);
        self.on(&view.speaker, CallScreen::toggle_speaker);
        self.on(&view.hangup, CallScreen::hang_up);
        self.on(&view.decline, CallScreen::decline);
        self.on(&view.accept, CallScreen::accept);
        self.on(&view.again, CallScreen::call_again);
        self.on(&view.close, CallScreen::dismiss);
        let weak = self.me.clone();
        on_held(&view.flip, move || {
            if let Some(this) = weak.upgrade() {
                this.show_menu(true);
            }
        });
        let weak = self.me.clone();
        on_held(&view.camera, move || {
            if let Some(this) = weak.upgrade() {
                this.show_menu(false);
            }
        });
        // A swipe, or the Escape key.
        let weak = self.me.clone();
        view.dialog.connect_close_attempt(move |_| {
            if let Some(this) = weak.upgrade() {
                this.leave();
            }
        });
        view
    }

    fn is_on(&self, serial: u64) -> bool {
        self.active.borrow().as_ref().is_some_and(|a| a.serial == serial)
    }

    /// Applies what is new of the call on screen.
    fn news(&self, call: CallInfo) {
        let ended = matches!(call.state, CallState::Ended { .. });
        {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut().filter(|a| !a.is_free()) else { return };
            a.connecting = (call.state == CallState::Connecting).then(|| a.connecting.unwrap_or_else(Instant::now));
            if a.info.camera_on != call.camera_on {
                // Turning it on once more is another try.
                (a.sight.failed, a.sight.none) = (None, false);
            }
            a.info = call;
        }
        if ended {
            return self.over();
        }
        self.start_video();
        self.rest_camera();
        self.aim();
        self.show();
    }

    /// The call on screen has ended.
    fn over(&self) {
        let (serial, end, text, left, repeating, video) = {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut() else { return };
            let repeating = a.step == Step::Repeating;
            a.step = Step::Over;
            a.sight = Sight::default();
            (a.serial, end_of(&a.info), end_text(&a.info), a.left, repeating, a.video.take())
        };
        drop(video);
        self.dismiss_menu();
        log::info!("[call] it ended");
        if repeating {
            return self.place();
        }
        match end {
            End::Gone => {
                self.take_away();
                (self.brief)(text.to_string());
                self.next();
            }
            End::Passes if left => self.go_on(text),
            // The one that waits is worth more than placing this one again.
            End::Stays if !self.waiting.borrow().is_empty() => self.go_on(text),
            End::Passes => {
                self.show();
                let weak = self.me.clone();
                glib::timeout_add_local_once(SAID, move || {
                    if let Some(this) = weak.upgrade()
                        && this.active.borrow().as_ref().is_some_and(|a| a.serial == serial && a.step == Step::Over)
                    {
                        this.dismiss();
                    }
                });
            }
            End::Stays => {
                self.come_back();
                self.show();
            }
        }
    }

    /// Takes away the screen of a call that is over.
    fn dismiss(&self) {
        self.take_away();
        self.next();
    }

    /// Leaves a call that is over for the one that waits, if there is one, and
    /// says in passing why it ended.
    fn go_on(&self, why: &str) {
        self.dismiss();
        match self.active.borrow().as_ref() {
            Some(a) => toasts::once_there(&a.view.toasts, toasts::USUAL, why),
            None => (self.toast)(why.to_string()),
        }
    }

    /// Asks for a call like the one that ended.
    fn place(&self) {
        let (serial, account, action) = {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut() else { return };
            a.step = Step::Placing;
            (a.serial, a.info.account.clone(), CallAction::Start { chat: a.info.chat.clone(), video: a.info.video })
        };
        self.show();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let answer = client.request(Request::Call { account, action }).await;
            let Some(this) = weak.upgrade() else { return };
            let e = match answer {
                Ok(Reply::Call { call }) => return this.placed(serial, call),
                Ok(_) => return this.forget(serial),
                Err(e) => e,
            };
            let given_up = this.unwanted.borrow().iter().any(|one| one.serial == serial);
            this.forget(serial);
            if given_up {
                // Nobody waits for it any more.
                return log::info!("[call] it was not placed: {e:#}");
            }
            // Unless the screen is of another call by now.
            if this.is_on(serial) {
                this.dismiss();
            }
            (this.toast)(explain(&e, "Could not start the call"));
        });
    }

    /// The service says which call it placed. News of it may have come before.
    fn placed(&self, serial: u64, call: String) {
        let account = {
            let mut unwanted = self.unwanted.borrow_mut();
            let Some(one) = unwanted.iter_mut().find(|one| one.serial == serial) else { return };
            let known = one.call.replace(call.clone());
            (known.as_ref() != Some(&call)).then(|| one.account.clone())
        };
        if let Some(account) = account {
            self.end_unwanted(account, call);
        }
    }

    /// Ends a call that was given up before there was news of it. Returns
    /// whether this is one: it gets no screen.
    fn give_up(&self, call: &CallInfo) -> bool {
        let first = {
            let mut unwanted = self.unwanted.borrow_mut();
            let Some(at) = unwanted.iter().position(|one| one.is(call)) else { return false };
            if matches!(call.state, CallState::Ended { .. }) {
                unwanted.remove(at);
                false
            } else {
                unwanted[at].call.replace(call.id.clone()).is_none()
            }
        };
        if first {
            self.end_unwanted(call.account.clone(), call.id.clone());
        }
        true
    }

    fn end_unwanted(&self, account: String, call: String) {
        log::info!("[call] it was given up while it was placed");
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let action = CallAction::Hangup { call: call.clone() };
            let Err(e) = client.request(Request::Call { account, action }).await else { return };
            let Some(this) = weak.upgrade() else { return };
            // It goes on, and needs its screen to be ended from.
            this.unwanted.borrow_mut().retain(|one| one.call.as_ref() != Some(&call));
            (this.toast)(explain(&e, "Could not end the call"));
        });
    }

    /// Nothing more is to come of what was asked for from this screen.
    fn forget(&self, serial: u64) {
        self.unwanted.borrow_mut().retain(|one| one.serial != serial);
    }

    // --------------------------------------------------------- the buttons

    fn accept(&self) {
        if let Some((info, _)) = self.current() {
            self.act(&info.account, CallAction::Accept { call: info.id });
        }
    }

    fn decline(&self) {
        if let Some((info, _)) = self.current() {
            self.act(&info.account, CallAction::Reject { call: info.id });
        }
    }

    fn hang_up(&self) {
        let Some((info, _)) = self.current() else { return };
        let step = self.active.borrow_mut().as_mut().map(|a| {
            let step = a.step;
            if step == Step::Repeating {
                // Hung up already, and now for good.
                a.step = Step::Going;
            }
            step
        });
        match step {
            Some(Step::Going) => self.act(&info.account, CallAction::Hangup { call: info.id }),
            Some(Step::Placing) => {
                if let Some(serial) = self.active.borrow().as_ref().map(|a| a.serial) {
                    let (account, chat, before) = (info.account, info.chat, info.id);
                    self.unwanted.borrow_mut().push(Unwanted { serial, account, chat, before, call: None });
                }
                self.dismiss();
            }
            Some(Step::Over) => self.dismiss(),
            Some(Step::Repeating) | None => {}
        }
    }

    fn mute(&self) {
        if let Some(info) = self.going() {
            self.act(&info.account, CallAction::Mute { call: info.id, muted: !info.muted });
        }
    }

    fn toggle_camera(&self) {
        if let Some(info) = self.going() {
            self.act(&info.account, CallAction::Camera { call: info.id, enabled: !info.camera_on });
        }
    }

    /// Places the call once more: at once when it is over, or as soon as the
    /// one that does not begin has ended.
    fn call_again(&self) {
        let going = {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut() else { return };
            let going = a.step == Step::Going;
            if going {
                a.step = Step::Repeating;
            }
            going
        };
        if !going {
            return self.place();
        }
        self.show();
        if let Some((info, _)) = self.current() {
            self.act(&info.account, CallAction::Hangup { call: info.id });
        }
    }

    // --------------------------------------------- the screen and the bar

    /// Goes elsewhere and lets the call go on. One that rings has to be
    /// answered or declined first.
    pub fn leave(&self) {
        let phase = self.active.borrow().as_ref().filter(|a| !a.left).map(Active::phase);
        match phase {
            Some(Phase::Over) => return self.dismiss(),
            Some(Phase::Going) => {}
            Some(Phase::Ringing) | None => return,
        }
        let view = {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut() else { return };
            a.left = true;
            // Nobody needs to know what cameras there are now.
            a.sight.watch = None;
            a.view.clone()
        };
        self.dismiss_menu();
        view.dialog.force_close();
        log::info!("[call] its screen was left");
        self.rest_camera();
        self.aim();
        self.show();
    }

    /// Goes back to the screen of the call.
    pub fn come_back(&self) {
        let (view, info, rested) = {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut().filter(|a| a.left) else { return };
            a.left = false;
            let rested = std::mem::take(&mut a.resting) && a.step == Step::Going;
            (a.view.clone(), a.info.clone(), rested)
        };
        if let Some(window) = self.window.upgrade() {
            view.dialog.present(Some(&window));
        }
        if rested {
            self.act(&info.account, CallAction::Camera { call: info.id, enabled: true });
        }
        self.start_video();
        self.aim();
        self.show();
    }

    /// Whether a window with a call may not be closed: nothing would be left
    /// to end it with. Its screen comes back instead.
    pub fn keeps_window(&self) -> bool {
        let phase = self.active.borrow().as_ref().map(Active::phase);
        match phase {
            Some(Phase::Over) => {
                self.take_away();
                false
            }
            Some(_) => {
                self.come_back();
                true
            }
            None => false,
        }
    }

    /// The window has room for more, or for less.
    pub fn refit(&self) {
        self.show();
    }

    fn show(&self) {
        let shown = self.active.borrow().as_ref().map(|a| (a.view.clone(), a.look(Instant::now()), a.left));
        let Some((view, look, left)) = shown else { return };
        view.show(&look);
        // On a wide window the screen is a card, and the bar is there as well.
        let stands = look.phase == Phase::Going && (left || fit::is_wide());
        self.bar.show(stands.then_some(&look));
    }

    // --------------------------------------------------------- the speaker

    /// Shows the button of the loudspeaker where there is something behind
    /// it. A service that lists the outputs of a call itself knows better.
    fn look_for_speaker(&self, serial: u64) {
        if self.client.has(feature::CALL_DETAIL) {
            return;
        }
        let weak = self.me.clone();
        glib::spawn_future_local(async move {
            let Some(speaker) = Speaker::find().await else { return };
            let Some(this) = weak.upgrade() else { return };
            log::info!("[call] the phone's call-audio service answers");
            speaker.on_change(move || {
                if let Some(this) = weak.upgrade() {
                    this.show();
                }
            });
            if let Some(a) = this.active.borrow_mut().as_mut().filter(|a| a.serial == serial) {
                a.speaker = Some(speaker);
            }
            this.show();
        });
    }

    fn toggle_speaker(&self) {
        let speaker = self.active.borrow().as_ref().and_then(|a| a.speaker.clone());
        let Some((speaker, on)) = speaker.and_then(|speaker| speaker.is_on().map(|on| (speaker, on))) else { return };
        glib::spawn_future_local(async move {
            // The button follows what the service says of itself.
            if let Err(e) = speaker.turn(!on).await {
                log::warn!("[call] loudspeaker: {e:#}");
            }
        });
    }

    // ---------------------------------------------------------- the camera

    /// Video runs only while the call is up and has a socket to carry it.
    fn start_video(&self) {
        let mut active = self.active.borrow_mut();
        let Some(a) = active.as_mut().filter(|a| a.step == Step::Going && a.info.video) else { return };
        if !a.left && a.sight.watch.is_none() {
            let weak = self.me.clone();
            a.sight.watch = Some(Watch::new(move || {
                if let Some(this) = weak.upgrade() {
                    this.cameras_changed();
                }
            }));
        }
        let Some(socket) = a.info.video_socket.as_deref().filter(|_| a.info.state == CallState::Active && a.video.is_none()) else { return };
        let (weak, serial) = (self.me.clone(), a.serial);
        let told = move |told| {
            if let Some(this) = weak.upgrade() {
                this.hear(serial, told);
            }
        };
        match VideoLink::start(socket, &a.view.remote, &a.view.local, told) {
            Ok(link) => a.video = Some(link),
            Err(e) => log::warn!("[call] video: {e:#}"),
        }
    }

    /// Nobody is filmed in passing: the camera of a call whose screen was
    /// left is off, and the other side is told so.
    fn rest_camera(&self) {
        let info = {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut().filter(|a| a.left && !a.resting && a.step == Step::Going) else { return };
            if !a.info.camera_on || a.info.state != CallState::Active {
                return;
            }
            a.resting = true;
            a.info.clone()
        };
        self.act(&info.account, CallAction::Camera { call: info.id, enabled: false });
    }

    /// Quarter turns the pictures of a camera get.
    fn turns(&self, camera: &str) -> u8 {
        self.turned.borrow().get(camera).copied().unwrap_or_else(|| cameras::turns(&self.settings.borrow(), camera))
    }

    /// Has the camera be as it should: open while a video call with it on is
    /// on screen, and the right one.
    fn aim(&self) {
        let mut missing = None;
        if let Some(a) = self.active.borrow_mut().as_mut() {
            let wanted = a.info.camera_on && !a.left && a.step == Step::Going;
            let (cameras, ready) = (a.cameras(), a.sight.watch.as_ref().is_some_and(Watch::is_ready));
            let Some(video) = &a.video else { return };
            if !wanted {
                if a.sight.open.take().is_some() | a.sight.changing.take().is_some() {
                    video.close_camera();
                }
                return;
            }
            if !ready {
                return;
            }
            let chosen = a.sight.chosen.as_deref().and_then(|id| cameras.iter().find(|camera| camera.id == id));
            if let Some(camera) = chosen.or_else(|| cameras::starting(&cameras, &self.settings.borrow())) {
                let shot = Shot { camera: camera.clone(), turns: self.turns(&camera.id) };
                let current = a.sight.changing.as_ref().map(|change| &change.shot).or(a.sight.open.as_ref());
                if current != Some(&shot) && a.sight.failed.as_ref() != Some(&shot) {
                    let ticket = video.open(shot.clone(), a.sight.open.clone());
                    a.sight.changing = Some(Change { ticket, shot });
                }
            } else if !std::mem::replace(&mut a.sight.none, true) {
                missing = Some(a.toast.clone());
            }
        }
        if let Some(toast) = missing {
            toast(tr("No camera found").to_string());
        }
    }

    /// One came or went, or they are known by now.
    fn cameras_changed(&self) {
        if let Some(a) = self.active.borrow_mut().as_mut() {
            (a.sight.failed, a.sight.none) = (None, false);
        }
        self.aim();
        self.show();
    }

    /// What became of a camera.
    fn hear(&self, serial: u64, told: Told) {
        let (mut used, mut failed, mut lost) = (None, None, false);
        if let Some(a) = self.active.borrow_mut().as_mut().filter(|a| a.serial == serial) {
            let sight = &mut a.sight;
            let mine = |ticket: u64| move |change: &mut Change| change.ticket == ticket;
            match told {
                Told::Open(ticket) => {
                    if let Some(change) = sight.changing.take_if(mine(ticket)) {
                        let camera = &change.shot.camera;
                        used = Some((camera.id.clone(), camera.facing));
                        sight.chosen = Some(camera.id.clone());
                        sight.open = Some(change.shot);
                    }
                }
                Told::Failed { ticket, back } => {
                    if let Some(change) = sight.changing.take_if(mine(ticket)) {
                        sight.failed = Some(change.shot);
                        if !back {
                            sight.open = None;
                        } else if let Some(open) = &sight.open {
                            sight.chosen = Some(open.camera.id.clone());
                        }
                        failed = Some(a.toast.clone());
                    }
                }
                Told::Lost(_) => {
                    if sight.changing.is_none() {
                        sight.failed = sight.open.take();
                        lost = sight.failed.is_some();
                    }
                }
            }
        }
        if let Some((camera, facing)) = used {
            self.remember(camera, facing);
        }
        if let Some(toast) = failed {
            toast(tr("Could not start that camera").to_string());
        }
        self.aim();
        self.show();
        if lost {
            let weak = self.me.clone();
            glib::timeout_add_local_once(REPLACED, move || {
                if let Some(this) = weak.upgrade() {
                    this.without_camera(serial);
                }
            });
        }
    }

    /// The camera stopped a moment ago. When no other one took its place it
    /// is turned off, so that the button and the other side say what is so.
    /// Turning it on is another try.
    fn without_camera(&self, serial: u64) {
        let found = {
            let active = self.active.borrow();
            let Some(a) = active.as_ref().filter(|a| a.serial == serial && a.step == Step::Going) else { return };
            if !a.info.camera_on || a.left || a.shot().is_some() {
                return;
            }
            // That there is none was said already.
            (!a.sight.none).then(|| a.toast.clone())
        };
        if let Some(toast) = found {
            toast(tr("Could not start that camera").to_string());
        }
        self.toggle_camera();
    }

    /// Keeps in mind which camera was used last.
    fn remember(&self, camera: String, facing: Facing) {
        let last = self.settings.borrow_mut().last_camera.replace(camera.clone());
        if last.as_ref() != Some(&camera) {
            self.save(cameras::used(&camera));
        }
        let mut back = self.back.borrow_mut();
        if facing == Facing::Back {
            *back = Some(camera);
        } else if back.is_none() {
            // From an earlier run, as far as the settings know.
            *back = last;
        }
    }

    fn save(&self, changes: serde_json::Value) {
        if self.client.has(feature::SETTINGS) {
            self.client.send(Request::SetSettings { changes });
        }
    }

    /// Goes to the camera across from the one in use.
    fn flip(&self) {
        let next = {
            let active = self.active.borrow();
            let Some(a) = active.as_ref() else { return };
            // One that does not start is not the way out of itself.
            let current = a.shot().or(a.sight.failed.as_ref()).map(|shot| shot.camera.id.as_str());
            let current = current.or(a.sight.chosen.as_deref()).unwrap_or_default();
            // From an earlier run, as far as the settings know.
            let last = self.settings.borrow().last_camera.clone();
            let back = self.back.borrow().clone().or(last);
            cameras::other(&a.cameras(), current, back.as_deref()).map(|camera| camera.id.clone())
        };
        if let Some(next) = next {
            self.choose(&next);
        }
    }

    fn choose(&self, camera: &str) {
        if let Some(a) = self.active.borrow_mut().as_mut() {
            a.sight.chosen = Some(camera.to_string());
            a.sight.failed = None;
        }
        self.aim();
        self.show();
    }

    /// Turns the pictures of the camera in use a quarter further.
    fn rotate(&self) {
        let camera = self.active.borrow().as_ref().and_then(|a| Some(a.shot()?.camera.id.clone()));
        let Some(camera) = camera else { return };
        let turns = (self.turns(&camera) + 1) % 4;
        self.turned.borrow_mut().insert(camera.clone(), turns);
        if let Some(a) = self.active.borrow_mut().as_mut() {
            a.sight.failed = None;
        }
        self.save(cameras::turned(&camera, turns));
        self.aim();
        self.show();
    }

    /// Opens the menu of the cameras. It belongs to the button that flips
    /// them, and to that of the camera where there is no other.
    fn show_menu(&self, of_flip: bool) {
        let (view, cameras, current) = {
            let active = self.active.borrow();
            let Some(a) = active.as_ref() else { return };
            (a.view.clone(), a.cameras(), a.shot().map(|shot| shot.camera.id.clone()))
        };
        if of_flip != (cameras.len() > 1) || self.menu.borrow().is_some() {
            return;
        }
        let column = sheet::column();
        for camera in cameras.iter().filter(|_| of_flip) {
            let row = sheet::row("camera-video-symbolic", &camera.name);
            if current.as_ref() == Some(&camera.id)
                && let Some(content) = row.child().and_downcast::<gtk::Box>()
            {
                content.append(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            let (weak, id) = (self.me.clone(), camera.id.clone());
            row.connect_clicked(move |row| {
                sheet::dismiss(row);
                if let Some(this) = weak.upgrade() {
                    this.choose(&id);
                }
            });
            column.append(&row);
        }
        if current.is_some() {
            // It stays open: half a turn takes two.
            let row = sheet::row("object-rotate-right-symbolic", tr("Rotate picture"));
            self.on(&row, CallScreen::rotate);
            column.append(&row);
        }
        if column.first_child().is_none() {
            return;
        }
        *self.menu.borrow_mut() = Some(column.downgrade());
        let weak = self.me.clone();
        let closed = move || {
            if let Some(this) = weak.upgrade() {
                this.menu.take();
            }
        };
        // Not a part of the button: while the camera changes that one cannot
        // be used, nor can what is in it.
        let place = if of_flip { &view.flip_place } else { &view.camera_place };
        sheet::open(place, None, column.upcast_ref(), closed);
    }

    fn dismiss_menu(&self) {
        let menu = self.menu.borrow().as_ref().and_then(|menu| menu.upgrade());
        if let Some(menu) = menu {
            sheet::dismiss(&menu);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, state: CallState) -> CallInfo {
        CallInfo {
            id: id.into(),
            account: "whatsapp-1".into(),
            chat: "c".into(),
            peer_name: "Ada".into(),
            video: false,
            outgoing: false,
            state,
            started_ts: 0,
            muted: false,
            camera_on: false,
            video_socket: None,
            ..Default::default()
        }
    }

    fn placed(state: CallState) -> CallInfo {
        CallInfo { outgoing: true, ..call("one", state) }
    }

    fn ended(reason: &str) -> CallInfo {
        CallInfo { ended: Some(reason.into()), ..placed(CallState::Ended { reason: reason.into() }) }
    }

    #[test]
    fn a_call_the_daemon_no_longer_has_is_over() {
        let calls = [call("one", CallState::Active)];
        assert!(still_there(Some("one"), &calls));
        assert!(still_there(None, &calls));
        // The daemon was restarted during the call, or the call ended
        // while it was out of reach.
        assert!(!still_there(Some("one"), &[]));
        assert!(!still_there(Some("one"), &[call("two", CallState::Ringing)]));
        assert!(!still_there(Some("one"), &[call("one", CallState::Ended { reason: "hung up".into() })]));
    }

    #[test]
    fn a_call_that_was_given_up_is_known_by_what_was_asked_for() {
        let mut one = Unwanted { serial: 1, account: "whatsapp-1".into(), chat: "c".into(), before: "old".into(), call: None };
        let new = placed(CallState::Dialing);
        assert!(one.is(&new));
        // The one it was to come after, one that comes in, and other people.
        assert!(!one.is(&CallInfo { id: "old".into(), ..new.clone() }));
        assert!(!one.is(&call("one", CallState::Ringing)));
        assert!(!one.is(&CallInfo { chat: "d".into(), ..new.clone() }));
        assert!(!one.is(&CallInfo { account: "whatsapp-2".into(), ..new.clone() }));
        // Once it is known, another call to the same person is another call.
        one.call = Some("one".into());
        assert!(one.is(&new));
        assert!(!one.is(&CallInfo { id: "two".into(), ..new.clone() }));
        // The service may name the person in another way than it was asked.
        assert!(one.is(&CallInfo { chat: "d".into(), ..new }));
    }

    #[test]
    fn the_chat_of_a_call_does_not_take_its_screen_away() {
        for raises in [true, false] {
            assert!(stays(Phase::Ringing, false, raises));
            assert!(!stays(Phase::Over, false, raises));
            // The bar stands for it: there is no screen to keep.
            assert!(!stays(Phase::Going, true, raises));
        }
        // An older service asks for the chat of a call that was answered on
        // its notification.
        assert!(stays(Phase::Going, false, false));
        assert!(!stays(Phase::Going, false, true));
    }

    #[test]
    fn a_call_says_why_it_ended() {
        let texts = [
            ("busy", tr("Busy")),
            ("missed", tr("No answer")),
            ("declined", tr("Declined")),
            ("connection_lost", tr("Connection lost")),
            ("failed", tr("The call failed")),
            ("elsewhere", tr("Answered on another device")),
            ("no_audio", tr("Could not use the microphone or the speaker")),
            ("hangup", tr("Call ended")),
            ("something new", tr("Call ended")),
            ("", tr("Call ended")),
        ];
        for (reason, text) in texts {
            assert_eq!(end_text(&ended(reason)), text, "{reason}");
            // A service that says it in one place only.
            assert_eq!(end_text(&CallInfo { ended: None, ..ended(reason) }), text, "{reason}");
        }
        let incoming = CallInfo { outgoing: false, ..ended("missed") };
        assert_eq!(end_text(&incoming), tr("Missed call"));
        assert_eq!(end_text(&CallInfo { video: true, ..incoming }), tr("Missed video call"));
    }

    #[test]
    fn the_screen_stays_as_long_as_there_is_something_to_say() {
        for reason in ["busy", "missed", "declined", "failed", "elsewhere", "no_audio"] {
            assert_eq!(end_of(&ended(reason)), End::Passes, "{reason}");
        }
        for reason in ["hangup", "something new", ""] {
            assert_eq!(end_of(&ended(reason)), End::Gone, "{reason}");
        }
        assert_eq!(end_of(&ended("connection_lost")), End::Stays);
        // A call of several is not placed again by one of them.
        let several = CallInfo { participants: vec![CallParticipant::default()], ..ended("connection_lost") };
        assert_eq!(end_of(&several), End::Passes);
        // The user knows who declined it.
        assert_eq!(end_of(&CallInfo { outgoing: false, ..ended("declined") }), End::Gone);
    }

    #[test]
    fn a_call_that_does_not_begin_can_be_placed_again() {
        let since = Instant::now();
        let after = |ms: u64| since + Duration::from_millis(ms);
        let stuck = placed(CallState::Connecting);
        assert!(!may_call_again(&stuck, Some(since), after(0)));
        assert!(!may_call_again(&stuck, Some(since), after(7_999)));
        assert!(may_call_again(&stuck, Some(since), after(8_000)));
        assert!(may_call_again(&stuck, Some(since), after(60_000)));
        // Nobody saw it begin to connect.
        assert!(!may_call_again(&stuck, None, after(60_000)));
        // One that somebody else placed is theirs to place again.
        assert!(!may_call_again(&CallInfo { outgoing: false, ..stuck.clone() }, Some(since), after(9_000)));
        let several = CallInfo { participants: vec![CallParticipant::default()], ..stuck.clone() };
        assert!(!may_call_again(&several, Some(since), after(9_000)));
        for state in [CallState::Dialing, CallState::Active, CallState::Ended { reason: "hangup".into() }] {
            assert!(!may_call_again(&placed(state), Some(since), after(9_000)));
        }
    }

    #[test]
    fn the_line_under_the_name_says_how_far_it_is() {
        let of = |call: &CallInfo| state_text(call, 100_000);
        assert_eq!(of(&call("one", CallState::Ringing)), tr("Incoming call"));
        assert_eq!(of(&CallInfo { video: true, ..call("one", CallState::Ringing) }), tr("Incoming video call"));
        assert_eq!(of(&placed(CallState::Dialing)), tr("Calling…"));
        assert_eq!(of(&placed(CallState::Connecting)), tr("Connecting…"));
        let up = CallInfo { started_ts: 58_000, ..placed(CallState::Active) };
        assert_eq!(of(&up), "0:42");
        // The clock of the service may be ahead of this one.
        assert_eq!(of(&CallInfo { started_ts: 100_500, ..up.clone() }), "0:00");
        assert_eq!(of(&CallInfo { reconnecting: true, ..up }), tr("Reconnecting…"));
        assert_eq!(of(&ended("busy")), tr("Busy"));
    }
}
