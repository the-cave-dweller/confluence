//! The bar over everything else while something is loaded in the player,
//! whichever conversation is on screen.

use std::rc::Rc;

use gtk::pango;
use gtk::prelude::*;

use crate::audio::{PlayState, Player, Track, speed_label};
use crate::bubbles::duration;
use crate::i18n::{decimal_mark, tr};
use crate::motion;
use crate::transfers::Key;

/// What the bar says is playing.
fn title(track: &Track) -> String {
    if track.title.is_empty() { track.label() } else { format!("{} · {}", track.title, track.label()) }
}

fn position(state: &PlayState) -> String {
    if state.waiting {
        return tr("Downloading…").to_string();
    }
    format!("{} / {}", duration(state.position_ms), duration(state.duration_ms))
}

fn icon_button(icon: &str, hint: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(hint));
    button.set_valign(gtk::Align::Center);
    button.add_css_class("flat");
    button.add_css_class("circular");
    button
}

/// Builds the bar. `open` is given the message of the track when the user
/// taps its name.
pub fn build(player: &Rc<Player>, open: impl Fn(Key) + 'static) -> gtk::Revealer {
    let play = icon_button("media-playback-pause-symbolic", tr("Pause"));
    let name = gtk::Label::new(None);
    name.set_xalign(0.0);
    name.set_ellipsize(pango::EllipsizeMode::End);
    let go = gtk::Button::new();
    go.set_child(Some(&name));
    go.set_hexpand(true);
    go.add_css_class("flat");
    go.add_css_class("player-title");
    let time = gtk::Label::new(None);
    time.add_css_class("caption");
    time.add_css_class("numeric");
    let pill = gtk::Button::with_label("");
    pill.add_css_class("speed-pill");
    pill.add_css_class("numeric");
    pill.set_valign(gtk::Align::Center);
    pill.set_tooltip_text(Some(tr("Playback speed")));
    let close = icon_button("window-close-symbolic", tr("Close"));

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.add_css_class("player-row");
    row.append(&play);
    row.append(&go);
    row.append(&time);
    row.append(&pill);
    row.append(&close);

    let shown = Rc::new(std::cell::Cell::new(0.0));
    let line = gtk::DrawingArea::new();
    line.set_content_height(2);
    line.add_css_class("player-line");
    let fraction = shown.clone();
    line.set_draw_func(move |area, cr, width, height| {
        let color = area.color();
        cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, color.alpha() as f64);
        cr.rectangle(0.0, 0.0, width as f64 * fraction.get(), height as f64);
        let _ = cr.fill();
    });
    let bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bar.add_css_class("player-bar");
    bar.append(&row);
    bar.append(&line);
    let root = gtk::Revealer::new();
    root.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    root.set_transition_duration(motion::NORMAL);
    root.set_child(Some(&bar));

    // The player outlives the bar and tells it what happens: the buttons
    // hold the player weakly, or neither would ever go.
    let each = |button: &gtk::Button, f: fn(&Rc<Player>)| {
        let player = Rc::downgrade(player);
        button.connect_clicked(move |_| {
            if let Some(player) = player.upgrade() {
                f(&player);
            }
        });
    };
    each(&play, |player| player.toggle());
    each(&pill, |player| player.cycle_speed());
    each(&close, |player| player.stop());
    let weak = Rc::downgrade(player);
    go.connect_clicked(move |_| {
        let track = weak.upgrade().and_then(|player| player.state().track);
        if let Some(track) = track.filter(|t| !t.is_take()) {
            open(track.key);
        }
    });

    let (weak, play) = (root.downgrade(), play.clone());
    player.listen(move |state| {
        let Some(root) = weak.upgrade() else { return false };
        // A recording that was not sent has its own row, where it is.
        let track = state.track.as_ref().filter(|track| !track.is_take());
        root.set_reveal_child(track.is_some());
        // On its way out it keeps what it said.
        if let Some(track) = track {
            motion::swap_icon(&play, if state.playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
            play.set_tooltip_text(Some(tr(if state.playing { "Pause" } else { "Play" })));
            name.set_text(&title(track));
            time.set_text(&position(state));
            pill.set_label(&speed_label(state.speed, decimal_mark()));
            shown.set(state.fraction());
            line.queue_draw();
        }
        true
    });
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use confluence_core::model::*;

    #[test]
    fn the_bar_names_the_sender_and_what_it_is() {
        let mut m = Message {
            id: "m".into(),
            sender_name: "Ana".into(),
            content: Content::Media(Media { kind: MediaKind::Voice, file_name: Some("voice.ogg".into()), ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(title(&Track::of(&m).unwrap()), format!("Ana · {}", tr("Voice message")));
        m.content = Content::Media(Media { kind: MediaKind::Audio, file_name: Some("Tone.wav".into()), ..Default::default() });
        assert_eq!(title(&Track::of(&m).unwrap()), "Ana · Tone.wav");
        m.sender_name.clear();
        assert_eq!(title(&Track::of(&m).unwrap()), "Tone.wav");
    }

    #[test]
    fn the_bar_says_that_it_waits() {
        let mut state = PlayState { position_ms: 3000, duration_ms: 7000, ..PlayState::default() };
        assert_eq!(position(&state), "0:03 / 0:07");
        state.waiting = true;
        assert_eq!(position(&state), tr("Downloading…"));
    }
}
