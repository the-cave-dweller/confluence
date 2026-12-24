//! The call screen: who, state, and the controls. The daemon owns the call
//! and its audio; video goes through `crate::video`.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use confluence_core::ipc::Request;
use confluence_core::model::*;

use crate::bubbles;
use crate::client::Client;
use crate::i18n::tr;
use crate::toasts::Toast;
use crate::video::VideoLink;

struct Active {
    info: CallInfo,
    dialog: adw::Dialog,
    status: gtk::Label,
    accept: gtk::Button,
    hangup: gtk::Button,
    mute: gtk::ToggleButton,
    camera: gtk::ToggleButton,
    remote: gtk::Picture,
    local: gtk::Picture,
    video: Option<VideoLink>,
}

pub struct CallScreen {
    client: Client,
    toast: Toast,
    /// For what is no news to the user: gone sooner.
    brief: Toast,
    active: RefCell<Option<Active>>,
    me: Weak<CallScreen>,
}

/// Whether the call on screen, if any, is one the daemon still has going.
fn still_there(current: Option<&str>, calls: &[CallInfo]) -> bool {
    current.is_none_or(|id| calls.iter().any(|c| c.id == id && !matches!(c.state, CallState::Ended { .. })))
}

fn round_button(icon: &str, tooltip: &str, class: Option<&str>) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("circular");
    button.add_css_class("call-button");
    if let Some(class) = class {
        button.add_css_class(class);
    }
    button
}

fn round_toggle(icon: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::new();
    button.set_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("circular");
    button.add_css_class("call-button");
    button
}

impl CallScreen {
    pub fn new(client: Client, toast: Toast, brief: Toast) -> Rc<CallScreen> {
        Rc::new_cyclic(|me| CallScreen { client, toast, brief, active: RefCell::new(None), me: me.clone() })
    }

    fn act(&self, account: &str, action: CallAction) {
        let (client, toast) = (self.client.clone(), self.toast.clone());
        let account = account.to_string();
        glib::spawn_future_local(async move {
            if let Err(e) = client.request(Request::Call { account, action }).await {
                toast(format!("{e:#}"));
            }
        });
    }

    /// Whether the call on screen is with this chat.
    pub fn is_for(&self, account: &str, chat: &str) -> bool {
        self.active.borrow().as_ref().is_some_and(|a| a.info.account == account && a.info.chat == chat)
    }

    /// Takes the screen away, whatever the call's state. Returns whether
    /// there was one.
    pub fn close(&self) -> bool {
        let Some(active) = self.active.borrow_mut().take() else { return false };
        active.dialog.force_close();
        true
    }

    /// Applies the calls the daemon has, all of them, after it was out of
    /// reach. A call on screen that is not among them ended meanwhile, and
    /// nothing else will ever say so.
    pub fn replace(&self, window: &adw::ApplicationWindow, calls: Vec<CallInfo>) {
        let current = self.active.borrow().as_ref().map(|a| a.info.id.clone());
        if !still_there(current.as_deref(), &calls) && self.close() {
            (self.brief)(tr("Call ended").to_string());
        }
        for call in calls {
            self.update(window, call);
        }
    }

    /// Applies a call's new state, opening or closing the screen as needed.
    pub fn update(&self, window: &adw::ApplicationWindow, call: CallInfo) {
        if let CallState::Ended { .. } = call.state {
            let ended = self.active.borrow().as_ref().is_some_and(|a| a.info.id == call.id);
            if ended && self.close() {
                (self.brief)(tr("Call ended").to_string());
            }
            return;
        }
        let other_call = self.active.borrow().as_ref().is_some_and(|a| a.info.id != call.id);
        if other_call {
            // One call at a time: a second one is declined, as a busy phone does.
            if call.state == CallState::Ringing {
                self.act(&call.account, CallAction::Reject { call: call.id.clone() });
            }
            return;
        }
        if self.active.borrow().is_none() {
            self.open(window, &call);
        }
        self.refresh(call);
    }

    fn open(&self, window: &adw::ApplicationWindow, call: &CallInfo) {
        let avatar = adw::Avatar::new(96, Some(&call.peer_name), true);
        let name = gtk::Label::new(Some(&call.peer_name));
        name.add_css_class("title-1");
        name.set_wrap(true);
        name.set_justify(gtk::Justification::Center);
        let status = gtk::Label::new(None);
        status.add_css_class("dim-label");
        status.add_css_class("numeric");

        let remote = gtk::Picture::new();
        remote.set_vexpand(true);
        remote.set_visible(false);
        remote.add_css_class("call-video");
        let local = gtk::Picture::new();
        local.set_size_request(96, 128);
        local.set_halign(gtk::Align::End);
        local.set_valign(gtk::Align::End);
        local.set_margin_end(12);
        local.set_margin_bottom(12);
        local.set_visible(false);
        local.add_css_class("call-video");
        let stage = gtk::Overlay::new();
        stage.set_child(Some(&remote));
        stage.add_overlay(&local);
        stage.set_vexpand(true);

        let who = gtk::Box::new(gtk::Orientation::Vertical, 12);
        who.set_valign(gtk::Align::Center);
        who.set_margin_top(24);
        who.append(&avatar);
        who.append(&name);
        who.append(&status);

        let mute = round_toggle("microphone-sensitivity-muted-symbolic", tr("Mute"));
        let camera = round_toggle("camera-video-symbolic", tr("Camera"));
        camera.set_visible(call.video);
        let accept = round_button("call-start-symbolic", tr("Accept"), Some("success"));
        let hangup = round_button("call-stop-symbolic", tr("Hang up"), Some("destructive-action"));
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        controls.set_halign(gtk::Align::Center);
        controls.set_margin_top(18);
        controls.set_margin_bottom(30);
        controls.append(&mute);
        controls.append(&camera);
        controls.append(&accept);
        controls.append(&hangup);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&who);
        body.append(&stage);
        body.append(&controls);

        let dialog = adw::Dialog::new();
        dialog.set_content_width(420);
        dialog.set_content_height(680);
        dialog.set_child(Some(&body));
        // Only hanging up ends a call; a stray swipe must not.
        dialog.set_can_close(false);

        let (weak, account) = (self.me.clone(), call.account.clone());
        let call_of = move |weak: &Weak<CallScreen>| -> Option<(Rc<CallScreen>, CallInfo)> {
            let this = weak.upgrade()?;
            let info = this.active.borrow().as_ref()?.info.clone();
            Some((this, info))
        };
        {
            let (weak, account, call_of) = (weak.clone(), account.clone(), call_of.clone());
            accept.connect_clicked(move |_| {
                if let Some((this, info)) = call_of(&weak) {
                    this.act(&account, CallAction::Accept { call: info.id });
                }
            });
        }
        {
            let (weak, account, call_of) = (weak.clone(), account.clone(), call_of.clone());
            hangup.connect_clicked(move |_| {
                if let Some((this, info)) = call_of(&weak) {
                    let action = if info.state == CallState::Ringing {
                        CallAction::Reject { call: info.id }
                    } else {
                        CallAction::Hangup { call: info.id }
                    };
                    this.act(&account, action);
                }
            });
        }
        {
            let (weak, account, call_of) = (weak.clone(), account.clone(), call_of.clone());
            mute.connect_toggled(move |b| {
                if let Some((this, info)) = call_of(&weak)
                    && info.muted != b.is_active()
                {
                    this.act(&account, CallAction::Mute { call: info.id, muted: b.is_active() });
                }
            });
        }
        {
            let (weak, account) = (weak.clone(), account.clone());
            camera.connect_toggled(move |b| {
                if let Some((this, info)) = call_of(&weak)
                    && info.camera_on != b.is_active()
                {
                    this.act(&account, CallAction::Camera { call: info.id, enabled: b.is_active() });
                }
            });
        }

        // Counts the call's length once it is answered.
        let weak = self.me.clone();
        let id = call.id.clone();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
            let active = this.active.borrow();
            let Some(a) = active.as_ref().filter(|a| a.info.id == id) else { return glib::ControlFlow::Break };
            if a.info.state == CallState::Active && a.info.started_ts > 0 {
                let elapsed = (glib::real_time() / 1000 - a.info.started_ts).max(0) as u64;
                a.status.set_text(&bubbles::duration(elapsed));
            }
            glib::ControlFlow::Continue
        });

        dialog.present(Some(window));
        *self.active.borrow_mut() = Some(Active {
            info: call.clone(),
            dialog,
            status,
            accept,
            hangup,
            mute,
            camera,
            remote,
            local,
            video: None,
        });
    }

    fn refresh(&self, call: CallInfo) {
        // The toggles below fire their handlers, which read `active`: update
        // the stored call first and touch the widgets with the borrow released.
        let (status, accept, hangup, mute, camera) = {
            let mut active = self.active.borrow_mut();
            let Some(a) = active.as_mut() else { return };
            a.info = call.clone();
            (a.status.clone(), a.accept.clone(), a.hangup.clone(), a.mute.clone(), a.camera.clone())
        };
        let ringing = call.state == CallState::Ringing;
        accept.set_visible(ringing);
        hangup.set_tooltip_text(Some(if ringing { tr("Decline") } else { tr("Hang up") }));
        mute.set_visible(!ringing);
        mute.set_active(call.muted);
        camera.set_visible(call.video);
        camera.set_active(call.camera_on);
        match &call.state {
            CallState::Ringing => {
                status.set_text(if call.video { tr("Incoming video call") } else { tr("Incoming call") })
            }
            CallState::Dialing => status.set_text(tr("Calling…")),
            CallState::Connecting => status.set_text(tr("Connecting…")),
            CallState::Active | CallState::Ended { .. } => {}
        }

        // Video runs only while the call is up and has a socket to carry it.
        let mut active = self.active.borrow_mut();
        let Some(a) = active.as_mut() else { return };
        let wanted = call.video && call.state == CallState::Active;
        match (&a.video, call.video_socket.as_deref()) {
            (None, Some(socket)) if wanted => match VideoLink::start(socket, &a.remote, &a.local, call.camera_on) {
                Ok(link) => {
                    a.remote.set_visible(true);
                    a.local.set_visible(call.camera_on);
                    a.video = Some(link);
                }
                Err(e) => log::warn!("[call] video: {e:#}"),
            },
            (Some(link), _) => {
                link.set_camera(call.camera_on);
                a.local.set_visible(call.camera_on);
            }
            _ => {}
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
}
