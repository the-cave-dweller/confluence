//! A voice message or an audio file in a conversation: one player whatever
//! the state of its file. Only the button and the line under the bars change.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::*;
use confluence_core::model::*;

use crate::audio::{PlayState, speed_label};
use crate::bubbles::{Action, Context, duration, size_text};
use crate::fit::{Fit, Lies, Size, Wrap};
use crate::i18n::{decimal_mark, tr};
use crate::media_tile::upload_icon;
use crate::ring::Ring;
use crate::seek_line::{SeekLine, Shape, Touch, pattern};
use crate::transfers::{self, Key, View};

/// Side of the play button, and with it the least height of the row.
const BUTTON: i32 = 44;
/// Width of the bars: on the narrowest window, and at most.
const BARS: (i32, i32) = (98, 240);
const BARS_HEIGHT: i32 = 28;
const FACE: i32 = 36;

/// What one looks like, smaller and in one line. It plays nothing.
pub fn sample(media: &Media, stamp: &gtk::Widget) -> gtk::Widget {
    let button = gtk::Button::from_icon_name("media-playback-start-symbolic");
    for class in ["circular", "voice-button"] {
        button.add_css_class(class);
    }
    button.set_valign(gtk::Align::Center);
    button.set_focusable(false);
    let line = SeekLine::new(Shape::Bars(media.waveform.clone()));
    line.set(0.4);
    let bars = Fit::new(&line.area, Size::Line { least: 28, most: 78, height: BARS_HEIGHT });
    let length = gtk::Label::new(media.duration_ms.map(duration).as_deref());
    length.add_css_class("caption");
    length.add_css_class("numeric");
    stamp.set_valign(gtk::Align::Center);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for part in [button.upcast_ref::<gtk::Widget>(), bars.upcast_ref(), length.upcast_ref(), stamp] {
        row.append(part);
    }
    row.upcast()
}

/// What the button does and shows, and what stands under the bars.
struct Voice {
    ctx: Rc<Context>,
    key: Key,
    media: Media,
    ring: Ring,
    button: gtk::Button,
    line: SeekLine,
    caption: gtk::Label,
    /// The sender, or the speed while this one is loaded.
    side: gtk::Stack,
    pill: gtk::Button,
    view: Cell<View>,
    /// It is on its way out, and whether its account tells how far it is.
    up: Option<bool>,
    /// The button stops the upload.
    stops: Cell<bool>,
    /// Whether it was the one loaded at the last look, and whether it could
    /// not be played.
    was: Cell<(bool, bool)>,
    /// What the button shows now.
    icon: RefCell<&'static str>,
}

/// The text under the bars. `loaded` is the position and the length while
/// the player has it.
fn caption(view: View, loaded: Option<(u64, u64)>, broken: bool, media: &Media) -> String {
    let length = media.duration_ms.filter(|ms| *ms > 0).map(duration);
    let size = media.size.filter(|bytes| *bytes > 0).map(size_text);
    if let Some((position, length)) = loaded {
        return format!("{} / {}", duration(position), duration(length));
    }
    match view {
        View::Waiting | View::Downloading { .. } => match view.percent() {
            Some(percent) => format!("{} {percent} %", tr("Downloading…")),
            None => tr("Downloading…").to_string(),
        },
        View::Failed => tr("Could not download").to_string(),
        View::Gone => tr("No longer on the server").to_string(),
        View::Here if broken => tr("Could not play the audio").to_string(),
        View::Here => length.or(size).unwrap_or_default(),
        View::NotHere => [length, size].into_iter().flatten().collect::<Vec<_>>().join(" · "),
    }
}

fn icon(view: View, playing: bool, broken: bool) -> &'static str {
    match view {
        _ if playing => "media-playback-pause-symbolic",
        View::Waiting | View::Downloading { .. } => "media-playback-stop-symbolic",
        View::Failed => "view-refresh-symbolic",
        View::Here if broken => "dialog-warning-symbolic",
        // A tap fetches it first when it is not here, and then plays it.
        _ => "media-playback-start-symbolic",
    }
}

fn hint(view: View, playing: bool) -> &'static str {
    match view {
        _ if playing => tr("Pause"),
        View::Waiting | View::Downloading { .. } => tr("Stop"),
        View::Failed => tr("Try again"),
        _ => tr("Play"),
    }
}

impl Voice {
    /// Shows what the player and the queue of downloads say. `state` is that
    /// of the player.
    fn refresh(&self, state: &PlayState) {
        let loaded = state.is(&self.key);
        let broken = state.broken.contains(&self.key);
        // An open file plays on after it was deleted, and one that was
        // cleaned meanwhile is looked for again once it is closed.
        let open = loaded && !state.waiting;
        let view = if open { View::Here } else { self.ctx.transfers.view(&self.key, &self.media) };
        let playing = open && state.playing;
        self.view.set(view);
        self.was.set((loaded, broken));

        let icon = icon(view, playing, broken && !open);
        let (icon, around, stops) = match self.up {
            // One's own voice can be heard while it leaves.
            Some(tells) => {
                let (up, stops) = self.ctx.transfers.upload(&self.key, tells);
                let stops = stops && !open;
                (upload_icon(stops, icon), up, stops)
            }
            None => (icon, view, false),
        };
        self.stops.set(stops);
        self.ring.show(icon, around);
        if self.icon.replace(icon) != icon || self.button.tooltip_text().is_none() {
            self.button.set_tooltip_text(Some(if stops { tr("Cancel") } else { hint(view, playing) }));
        }
        let times = open.then_some((state.position_ms, state.duration_ms));
        self.caption.set_text(&caption(view, times, broken, &self.media));
        if open {
            self.line.follow(state.playhead());
        } else {
            self.line.rest();
        }
        self.line.set_active(open || (matches!(view, View::Here | View::NotHere) && !broken));
        self.side.set_visible_child_name(if loaded { "speed" } else { "face" });
        self.pill.set_label(&speed_label(state.speed, decimal_mark()));
    }

    /// Follows the player, which reports several times a second: a message
    /// that is not concerned looks at nothing.
    fn played(&self, state: &PlayState) {
        let now = (state.is(&self.key), state.broken.contains(&self.key));
        if now.0 || now != self.was.get() {
            self.refresh(state);
        }
    }

    fn tapped(&self) {
        let state = self.ctx.player.state();
        if state.is(&self.key) && !state.waiting {
            self.ctx.player.toggle();
        } else if self.view.get().is_coming() || self.stops.get() {
            self.ctx.transfers.cancel(self.key.clone());
        } else {
            (self.ctx.on_action)(Action::Play { message: self.key.2.clone(), from: 0.0 });
        }
    }

    fn sought(&self, to: f64, touch: Touch) {
        let state = self.ctx.player.state();
        if state.is(&self.key) && !state.waiting {
            self.ctx.player.seek(to, touch == Touch::Drags);
        } else if touch == Touch::Lets {
            (self.ctx.on_action)(Action::Play { message: self.key.2.clone(), from: to });
        }
    }
}

/// The sender's face, with a microphone on it for a voice message.
fn face(ctx: &Context, m: &Message, voice: bool) -> gtk::Widget {
    let name = if m.sender_name.is_empty() && m.outgoing { tr("You") } else { &m.sender_name };
    let avatar = adw::Avatar::new(FACE, Some(name), true);
    if !m.outgoing {
        let picture = if ctx.group { (ctx.face_of)(&m.sender) } else { ctx.avatar.clone() };
        avatar.set_custom_image(picture.as_ref());
    }
    let framed = gtk::Overlay::new();
    framed.set_child(Some(&avatar));
    framed.set_valign(gtk::Align::Center);
    framed.set_halign(gtk::Align::Center);
    if voice {
        let badge = gtk::Image::from_icon_name("audio-input-microphone-symbolic");
        badge.set_pixel_size(10);
        badge.add_css_class("voice-badge");
        badge.set_halign(gtk::Align::Start);
        badge.set_valign(gtk::Align::End);
        framed.add_overlay(&badge);
    }
    framed.upcast()
}

/// Builds the player for a message. `stamp`, its time and marks, goes at the
/// end of the line under the bars, or in another one where both do not fit.
pub fn build(ctx: &Rc<Context>, m: &Message, media: &Media, stamp: Option<&gtk::Widget>) -> gtk::Widget {
    let voice = media.kind == MediaKind::Voice;
    let ring = Ring::new(BUTTON, 20);
    let button = gtk::Button::new();
    button.set_child(Some(&ring.root));
    button.add_css_class("circular");
    button.add_css_class("voice-button");
    button.set_valign(gtk::Align::Center);

    let line = SeekLine::new(if !voice {
        Shape::Line
    } else if media.waveform.is_empty() {
        Shape::Bars(pattern(&m.id))
    } else {
        Shape::Bars(media.waveform.clone())
    });
    let area = Fit::new(&line.area, Size::Line { least: BARS.0, most: BARS.1, height: BARS_HEIGHT });
    area.set_hexpand(true);

    let caption = gtk::Label::new(None);
    caption.set_xalign(0.0);
    caption.set_ellipsize(pango::EllipsizeMode::End);
    caption.add_css_class("caption");
    caption.add_css_class("numeric");
    let under = Wrap::new(6, if stamp.is_some() { Lies::Apart } else { Lies::AtStart });
    under.append(&caption);
    if voice && !m.outgoing && !m.played {
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("unplayed-dot");
        dot.set_valign(gtk::Align::Center);
        under.append(&dot);
    }
    if let Some(stamp) = stamp {
        under.append(stamp);
    }

    let middle = gtk::Box::new(gtk::Orientation::Vertical, 0);
    middle.set_valign(gtk::Align::Center);
    middle.set_hexpand(true);
    if let Some(name) = media.file_name.as_ref().filter(|name| !voice && !name.is_empty()) {
        let title = gtk::Label::new(Some(name));
        title.set_xalign(0.0);
        title.set_ellipsize(pango::EllipsizeMode::Middle);
        title.set_max_width_chars(28);
        title.add_css_class("heading");
        middle.append(&title);
    }
    middle.append(&area);
    middle.append(&under);

    let pill = gtk::Button::with_label("");
    pill.add_css_class("speed-pill");
    pill.add_css_class("numeric");
    pill.set_tooltip_text(Some(tr("Playback speed")));
    pill.set_valign(gtk::Align::Center);
    pill.set_halign(gtk::Align::Center);
    let side = gtk::Stack::new();
    side.set_transition_type(gtk::StackTransitionType::Crossfade);
    side.set_transition_duration(crate::motion::QUICK);
    side.add_named(&face(ctx, m, voice), Some("face"));
    side.add_named(&pill, Some("speed"));

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_size_request(-1, BUTTON);
    row.append(&button);
    row.append(&middle);
    row.append(&side);

    let voice = Rc::new(Voice {
        ctx: ctx.clone(),
        key: transfers::key_of(m),
        media: media.clone(),
        ring,
        button,
        line,
        caption,
        side,
        pill,
        view: Cell::new(View::NotHere),
        up: ctx.going_up(m),
        stops: Cell::new(false),
        was: Cell::new((false, false)),
        icon: RefCell::new(""),
    });
    let weak = Rc::downgrade(&voice);
    voice.button.connect_clicked(move |_| {
        if let Some(voice) = weak.upgrade() {
            voice.tapped();
        }
    });
    let weak = Rc::downgrade(&voice);
    voice.line.on_seek(move |to, touch| {
        if let Some(voice) = weak.upgrade() {
            voice.sought(to, touch);
        }
    });
    let player = Rc::downgrade(&ctx.player);
    voice.pill.connect_clicked(move |pill| {
        if let Some(player) = player.upgrade() {
            player.cycle_speed();
            crate::motion::pop(pill);
        }
    });
    let weak = Rc::downgrade(&voice);
    ctx.transfers.listen(voice.key.clone(), &row, move |_| {
        if let Some(voice) = weak.upgrade() {
            voice.refresh(&voice.ctx.player.state());
        }
    });
    voice.refresh(&ctx.player.state());
    let weak = Rc::downgrade(&voice);
    ctx.player.listen(move |state| weak.upgrade().map(|voice| voice.played(state)).is_some());
    // The row keeps what works it; nothing in there holds the row.
    row.connect_map(move |_| voice.refresh(&voice.ctx.player.state()));
    row.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_for_each_state() {
        let media = Media { duration_ms: Some(7000), size: Some(18_000), ..Default::default() };
        let says = |view, loaded, broken| caption(view, loaded, broken, &media);
        assert_eq!(says(View::Here, None, false), "0:07");
        assert_eq!(says(View::Here, Some((3000, 7000)), false), "0:03 / 0:07");
        assert_eq!(says(View::NotHere, None, false), "0:07 · 18 kB");
        assert_eq!(says(View::Waiting, None, false), tr("Downloading…"));
        assert_eq!(says(View::Downloading { done: 1, total: None }, None, false), tr("Downloading…"));
        assert_eq!(says(View::Downloading { done: 45, total: Some(100) }, None, false), format!("{} 45 %", tr("Downloading…")));
        assert_eq!(says(View::Failed, None, false), tr("Could not download"));
        assert_eq!(says(View::Gone, None, false), tr("No longer on the server"));
        assert_eq!(says(View::Here, None, true), tr("Could not play the audio"));
        // Of one that does not say how long it is, the size at least.
        let bare = Media { size: Some(18_000), ..Default::default() };
        assert_eq!(caption(View::Here, None, false, &bare), "18 kB");
        assert_eq!(caption(View::NotHere, None, false, &bare), "18 kB");
        assert_eq!(caption(View::Here, None, false, &Media::default()), "");
    }

    #[test]
    fn the_button_says_what_a_tap_does() {
        assert_eq!(icon(View::Here, false, false), "media-playback-start-symbolic");
        assert_eq!(icon(View::Here, true, false), "media-playback-pause-symbolic");
        assert_eq!(icon(View::Here, false, true), "dialog-warning-symbolic");
        assert_eq!(icon(View::NotHere, false, false), "media-playback-start-symbolic");
        assert_eq!(icon(View::Gone, false, false), "media-playback-start-symbolic");
        assert_eq!(icon(View::Waiting, false, false), "media-playback-stop-symbolic");
        assert_eq!(icon(View::Downloading { done: 0, total: None }, false, false), "media-playback-stop-symbolic");
        assert_eq!(icon(View::Failed, false, false), "view-refresh-symbolic");
    }
}
