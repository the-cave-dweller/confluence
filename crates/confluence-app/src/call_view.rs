//! How a call looks: its screen, and the bar that stands for it while the
//! user is elsewhere. What there is to show comes as a `Look`; `crate::call`
//! decides it, and hears of the buttons.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::{gdk, pango};

use crate::fit::{Fit, Size};
use crate::i18n::{tr, trf2};
use crate::motion;

/// The picture of who it is with, and the two rings behind it.
const FACE: i32 = 128;
const RINGS: [i32; 2] = [168, 208];
/// One's own picture, over the other one: its longer and its shorter side.
const OWN: (i32, i32) = (128, 96);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    /// Somebody calls: it can be answered or not.
    Ringing,
    /// It goes on, or is about to.
    #[default]
    Going,
    Over,
}

/// All that a call has to show.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Look {
    pub phase: Phase,
    pub name: String,
    /// The file with the picture of who it is with.
    pub face: Option<String>,
    /// The icon and the name of the network it goes through.
    pub network: Option<(&'static str, String)>,
    pub status: String,
    /// It rings, here or at the other end.
    pub pulses: bool,
    pub muted: bool,
    /// Whether the camera is on, in a video call.
    pub camera: Option<bool>,
    /// Whether the camera can be changed right now, where there are several.
    pub flip: Option<bool>,
    /// Whether the sound goes to the loudspeaker, where that can be chosen.
    pub speaker: Option<bool>,
    /// The microphone and the camera are there to be turned on and off.
    pub live: bool,
    /// Offers to place the call once more.
    pub again: bool,
    /// There are pictures, of either side.
    pub pictures: bool,
    /// One's own camera sends.
    pub own: bool,
}

/// `camera-switch-symbolic` came late to the icon themes.
fn flip_icon() -> &'static str {
    let theme = gdk::Display::default().map(|display| gtk::IconTheme::for_display(&display));
    let there = theme.is_some_and(|theme| theme.has_icon("camera-switch-symbolic"));
    if there { "camera-switch-symbolic" } else { "confluence-camera-switch-symbolic" }
}

fn round(icon: &str, hint: &str, class: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(hint));
    button.set_halign(gtk::Align::Center);
    button.add_css_class("circular");
    button.add_css_class("call-button");
    if !class.is_empty() {
        button.add_css_class(class);
    }
    button
}

/// A button with what it does written under it.
fn captioned(button: &gtk::Button, caption: &str) -> gtk::Box {
    let label = gtk::Label::new(Some(caption));
    label.add_css_class("caption");
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    column.append(button);
    column.append(&label);
    column
}

fn put_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

pub struct View {
    pub dialog: adw::Dialog,
    /// For what there is to tell while the screen is over everything else.
    pub toasts: adw::ToastOverlay,
    /// Goes elsewhere without hanging up.
    pub leave: gtk::Button,
    network: gtk::Box,
    network_icon: gtk::Image,
    network_name: gtk::Label,
    who: gtk::Box,
    portrait: gtk::Overlay,
    rings: [gtk::Box; 2],
    avatar: adw::Avatar,
    name: gtk::Label,
    status: gtk::Label,
    pub again: gtk::Button,
    stage: gtk::Overlay,
    pub remote: gtk::Picture,
    pub local: gtk::Picture,
    own: Fit,
    controls: gtk::Box,
    pub mute: gtk::Button,
    pub camera: gtk::Button,
    pub camera_place: gtk::Box,
    pub flip: gtk::Button,
    pub flip_place: gtk::Box,
    pub speaker: gtk::Button,
    speaker_column: gtk::Box,
    pub hangup: gtk::Button,
    answers: gtk::CenterBox,
    pub decline: gtk::Button,
    pub accept: gtk::Button,
    after: gtk::Box,
    pub close: gtk::Button,
    shown: RefCell<Option<Look>>,
}

impl View {
    pub fn new() -> View {
        let leave = gtk::Button::from_icon_name("pan-down-symbolic");
        leave.set_tooltip_text(Some(tr("Back")));
        leave.add_css_class("flat");
        leave.add_css_class("circular");
        leave.add_css_class("call-leave");
        let (network_icon, network_name) = (gtk::Image::new(), gtk::Label::new(None));
        network_name.set_ellipsize(pango::EllipsizeMode::End);
        let network = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        network.add_css_class("dim-label");
        network.set_hexpand(true);
        network.set_halign(gtk::Align::End);
        network.append(&network_icon);
        network.append(&network_name);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        top.add_css_class("call-top");
        top.append(&leave);
        top.append(&network);

        let ring = |size: i32| {
            let ring = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            ring.set_size_request(size, size);
            ring.set_halign(gtk::Align::Center);
            ring.set_valign(gtk::Align::Center);
            ring.add_css_class("call-ring");
            ring
        };
        let rings = RINGS.map(ring);
        rings[1].add_css_class("outer");
        let avatar = adw::Avatar::new(FACE, None, true);
        avatar.set_halign(gtk::Align::Center);
        avatar.set_valign(gtk::Align::Center);
        let portrait = gtk::Overlay::new();
        portrait.set_child(Some(&rings[1]));
        portrait.add_overlay(&rings[0]);
        portrait.add_overlay(&avatar);
        let name = gtk::Label::new(None);
        name.set_wrap(true);
        name.set_wrap_mode(pango::WrapMode::WordChar);
        name.set_lines(2);
        name.set_ellipsize(pango::EllipsizeMode::End);
        name.set_justify(gtk::Justification::Center);
        let status = gtk::Label::new(None);
        status.add_css_class("dim-label");
        status.add_css_class("numeric");
        status.set_wrap(true);
        status.set_justify(gtk::Justification::Center);
        let again = gtk::Button::with_label(tr("Call again"));
        again.add_css_class("flat");
        again.add_css_class("call-again");
        again.set_halign(gtk::Align::Center);
        let who = gtk::Box::new(gtk::Orientation::Vertical, 8);
        who.add_css_class("call-who");
        who.set_valign(gtk::Align::Center);
        who.append(&portrait);
        who.append(&name);
        who.append(&status);
        who.append(&again);

        let remote = gtk::Picture::new();
        remote.add_css_class("call-video");
        let local = gtk::Picture::new();
        local.add_css_class("call-video");
        // A picture would take all the room it has pixels for.
        let own = Fit::new(&local, Size::Line { least: OWN.0, most: OWN.0, height: OWN.1 });
        own.add_css_class("call-own");
        own.set_halign(gtk::Align::End);
        own.set_valign(gtk::Align::End);
        let weak = own.downgrade();
        local.connect_paintable_notify(move |local| {
            let (Some(own), Some(picture)) = (weak.upgrade(), local.paintable()) else { return };
            let stands = picture.intrinsic_height() > picture.intrinsic_width();
            let (width, height) = if stands { (OWN.1, OWN.0) } else { OWN };
            own.set_size(Size::Line { least: width, most: width, height });
        });
        let stage = gtk::Overlay::new();
        stage.set_child(Some(&remote));
        stage.add_overlay(&own);
        stage.set_vexpand(true);

        let mute = round("audio-input-microphone-symbolic", tr("Mute"), "");
        let camera = round("camera-video-symbolic", tr("Camera"), "");
        let flip = round(flip_icon(), tr("Switch camera"), "small");
        flip.set_valign(gtk::Align::Start);
        let flip_place = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        flip_place.set_valign(gtk::Align::Start);
        flip_place.append(&flip);
        let speaker = round("audio-volume-high-symbolic", tr("Speaker"), "");
        let hangup = round("call-stop-symbolic", tr("Hang up"), "ends");
        let (camera_place, speaker_column) = (captioned(&camera, tr("Camera")), captioned(&speaker, tr("Speaker")));
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        controls.add_css_class("call-controls");
        controls.set_halign(gtk::Align::Center);
        controls.append(&captioned(&mute, tr("Mute")));
        controls.append(&camera_place);
        controls.append(&flip_place);
        controls.append(&speaker_column);
        controls.append(&captioned(&hangup, tr("Hang up")));

        // Far from one another, so that neither is hit for the other.
        let decline = round("call-stop-symbolic", tr("Decline"), "ends");
        let accept = round("call-start-symbolic", tr("Accept"), "success");
        for button in [&decline, &accept] {
            button.add_css_class("large");
        }
        let answers = gtk::CenterBox::new();
        answers.add_css_class("call-answers");
        answers.set_start_widget(Some(&captioned(&decline, tr("Decline"))));
        answers.set_end_widget(Some(&captioned(&accept, tr("Accept"))));

        let close = round("window-close-symbolic", tr("Close"), "");
        let after = captioned(&close, tr("Close"));
        after.add_css_class("call-controls");
        after.set_halign(gtk::Align::Center);

        let upper = gtk::Box::new(gtk::Orientation::Vertical, 0);
        upper.append(&top);
        upper.append(&who);
        upper.append(&stage);
        // Above the buttons: nothing may cover the one that hangs up.
        let toasts = adw::ToastOverlay::new();
        toasts.set_vexpand(true);
        toasts.set_child(Some(&upper));
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.add_css_class("call-page");
        page.append(&toasts);
        page.append(&controls);
        page.append(&answers);
        page.append(&after);
        let dialog = adw::Dialog::new();
        dialog.set_content_width(420);
        dialog.set_content_height(680);
        dialog.set_child(Some(&page));
        // Only hanging up ends a call; a stray swipe must not.
        dialog.set_can_close(false);
        View {
            dialog,
            toasts,
            leave,
            network,
            network_icon,
            network_name,
            who,
            portrait,
            rings,
            avatar,
            name,
            status,
            again,
            stage,
            remote,
            local,
            own,
            controls,
            mute,
            camera,
            camera_place,
            flip,
            flip_place,
            speaker,
            speaker_column,
            hangup,
            answers,
            decline,
            accept,
            after,
            close,
            shown: RefCell::new(None),
        }
    }

    /// Shows a call as it is now.
    pub fn show(&self, look: &Look) {
        let before = self.shown.replace(Some(look.clone()));
        if before.as_ref() == Some(look) {
            return;
        }
        if before.as_ref().is_none_or(|before| (&before.name, &before.face) != (&look.name, &look.face)) {
            self.avatar.set_text(Some(&look.name));
            let face = look.face.as_deref().and_then(|file| gdk::Texture::from_filename(file).ok());
            self.avatar.set_custom_image(face.as_ref());
            self.name.set_text(&look.name);
        }
        self.network.set_visible(look.network.is_some());
        if let Some((icon, name)) = &look.network {
            self.network_icon.set_icon_name(Some(icon));
            self.network_name.set_text(name);
        }
        self.leave.set_visible(look.phase == Phase::Going);
        self.status.set_text(&look.status);
        if before.as_ref().is_some_and(|before| is_other_state(&before.status, &look.status)) {
            motion::fade(&self.status);
        }
        // Its place is kept: nothing moves when it comes.
        self.again.set_visible(look.again || !look.pictures);
        self.again.set_opacity(if look.again { 1.0 } else { 0.0 });
        self.again.set_sensitive(look.again);
        // The pictures take the place of the face.
        self.portrait.set_visible(!look.pictures);
        self.who.set_vexpand(!look.pictures);
        put_class(&self.name, "title-1", !look.pictures);
        put_class(&self.name, "title-4", look.pictures);
        self.stage.set_visible(look.pictures);
        if look.pictures && before.as_ref().is_some_and(|before| !before.pictures) {
            motion::fade(&self.stage);
        }
        self.own.set_visible(look.own);
        for ring in &self.rings {
            put_class(ring, "m-live", look.pulses);
        }

        self.controls.set_visible(look.phase == Phase::Going);
        self.answers.set_visible(look.phase == Phase::Ringing);
        self.after.set_visible(look.phase == Phase::Over);
        show_mute(&self.mute, look);
        put_class(&self.mute, "lit", look.muted);
        self.camera_place.set_visible(look.camera.is_some());
        let off = look.camera == Some(false);
        motion::swap_icon(&self.camera, if off { "camera-disabled-symbolic" } else { "camera-video-symbolic" });
        put_class(&self.camera, "lit", off);
        self.camera.set_sensitive(look.live);
        self.flip_place.set_visible(look.flip.is_some());
        self.flip.set_sensitive(look.flip == Some(true));
        self.speaker_column.set_visible(look.speaker.is_some());
        put_class(&self.speaker, "lit", look.speaker == Some(true));
        let there = 2 + [look.camera.is_some(), look.flip.is_some(), look.speaker.is_some()].iter().filter(|is| **is).count();
        // Five of them just fit on the narrowest phone.
        self.controls.set_spacing([28, 24, 14, 6][there - 2]);
    }
}

/// Whether what is said of a call is another thing, and not only its length a
/// second later.
fn is_other_state(before: &str, now: &str) -> bool {
    let is_length = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
    before != now && !(is_length(before) && is_length(now))
}

/// What the microphone does, and what a tap would change.
fn show_mute(button: &gtk::Button, look: &Look) {
    motion::swap_icon(button, if look.muted { "microphone-sensitivity-muted-symbolic" } else { "audio-input-microphone-symbolic" });
    button.set_tooltip_text(Some(tr(if look.muted { "Turn the microphone on" } else { "Mute" })));
    button.set_sensitive(look.live);
}

/// The bar over everything else while there is a call.
pub struct Bar {
    pub root: gtk::Revealer,
    /// Goes back to the screen of the call.
    pub back: gtk::Button,
    text: gtk::Label,
    pub mute: gtk::Button,
    pub hangup: gtk::Button,
}

impl Bar {
    pub fn new() -> Bar {
        let text = gtk::Label::new(None);
        text.set_xalign(0.0);
        text.set_ellipsize(pango::EllipsizeMode::End);
        text.add_css_class("numeric");
        let back = gtk::Button::new();
        back.set_child(Some(&text));
        back.set_hexpand(true);
        back.add_css_class("flat");
        back.add_css_class("call-back");
        let button = |icon: &str, hint: &str| {
            let button = gtk::Button::from_icon_name(icon);
            button.set_tooltip_text(Some(hint));
            button.set_valign(gtk::Align::Center);
            button.add_css_class("flat");
            button.add_css_class("circular");
            button
        };
        let mute = button("audio-input-microphone-symbolic", tr("Mute"));
        let hangup = button("call-stop-symbolic", tr("Hang up"));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("call-bar");
        row.append(&back);
        row.append(&mute);
        row.append(&hangup);
        let root = gtk::Revealer::new();
        root.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        root.set_transition_duration(motion::NORMAL);
        root.set_child(Some(&row));
        Bar { root, back, text, mute, hangup }
    }

    /// Shows a call, or that there is none to come back to.
    pub fn show(&self, look: Option<&Look>) {
        self.root.set_reveal_child(look.is_some());
        // On its way out it keeps what it said.
        let Some(look) = look else { return };
        self.text.set_text(&trf2("Call with {} · {}", &look.name, &look.status));
        show_mute(&self.mute, look);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_length_of_a_call_is_no_other_state() {
        assert!(is_other_state("Calling…", "Connecting…"));
        assert!(is_other_state("Connecting…", "0:00"));
        assert!(!is_other_state("0:59", "1:00"));
        assert!(!is_other_state("Calling…", "Calling…"));
        assert!(is_other_state("1:00", "Call ended"));
    }
}
