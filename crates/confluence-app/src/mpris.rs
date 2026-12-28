//! The player on the session bus, as MPRIS: media keys, headset buttons and
//! the controls a shell shows on its lock screen.
//!
//! It is there only while something is loaded: a shell keeps a place for
//! every player it finds.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::gio;
use gtk::glib;
use gtk::glib::variant::ObjectPath;
use gtk::prelude::*;
use confluence_core::APP_ID;

use crate::audio::{PlayState, Player, Track};
use crate::i18n::trf;

const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
/// The path that stands for no track at all.
const NO_TRACK: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";

const INTERFACES: &str = r#"<node>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <method name="Seek"><arg name="Offset" type="x" direction="in"/></method>
    <method name="SetPosition">
      <arg name="TrackId" type="o" direction="in"/>
      <arg name="Position" type="x" direction="in"/>
    </method>
    <method name="OpenUri"><arg name="Uri" type="s" direction="in"/></method>
    <signal name="Seeked"><arg name="Position" type="x"/></signal>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="Rate" type="d" access="readwrite"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Volume" type="d" access="read"/>
    <property name="Position" type="x" access="read"/>
    <property name="MinimumRate" type="d" access="read"/>
    <property name="MaximumRate" type="d" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>"#;

type Properties = Vec<(&'static str, glib::Variant)>;

fn micros(ms: u64) -> i64 {
    ms.saturating_mul(1000).min(i64::MAX as u64) as i64
}

/// The title a shell shows: whose voice message it is, or the file's name.
fn title(track: &Track) -> String {
    let named = track.file_name.as_ref().is_some_and(|name| !name.is_empty());
    if track.outgoing || track.title.is_empty() || track.kind == confluence_core::model::MediaKind::Audio && named {
        track.label()
    } else {
        trf("Voice message from {}", &track.title)
    }
}

/// The path that names a track: any text, in the letters a path may have.
fn track_path(track: Option<&Track>) -> ObjectPath {
    let path = track.map(|track| {
        let (account, chat, message) = &track.key;
        let mut path = String::from("/app/confluence/track/t");
        for byte in format!("{account}/{chat}/{message}").bytes() {
            if byte.is_ascii_alphanumeric() { path.push(byte as char) } else { path += &format!("_{byte:02x}") }
        }
        path
    });
    ObjectPath::try_from(path.unwrap_or_else(|| NO_TRACK.into())).expect("only letters a path may have")
}

/// What the player interface says for a state of the player, apart from the
/// position, which is asked for and never told.
fn properties(state: &PlayState) -> Properties {
    let track = state.track.as_ref();
    let loaded = track.is_some();
    let status = if !loaded {
        "Stopped"
    } else if state.playing {
        "Playing"
    } else {
        "Paused"
    };
    let metadata = glib::VariantDict::new(None);
    metadata.insert_value("mpris:trackid", &track_path(track).to_variant());
    if let Some(track) = track {
        metadata.insert_value("xesam:title", &title(track).to_variant());
        if state.duration_ms > 0 {
            metadata.insert_value("mpris:length", &micros(state.duration_ms).to_variant());
        }
    }
    // A file still on its way has no place to go to.
    let seeks = loaded && !state.waiting && state.duration_ms > 0;
    vec![
        ("PlaybackStatus", status.to_variant()),
        ("Rate", (state.speed as f64 / 100.0).to_variant()),
        ("Metadata", metadata.end()),
        ("Volume", 1.0f64.to_variant()),
        ("MinimumRate", 1.0f64.to_variant()),
        ("MaximumRate", 2.0f64.to_variant()),
        ("CanGoNext", state.has_next.to_variant()),
        ("CanGoPrevious", loaded.to_variant()),
        ("CanPlay", loaded.to_variant()),
        ("CanPause", loaded.to_variant()),
        ("CanSeek", seeks.to_variant()),
        ("CanControl", true.to_variant()),
    ]
}

/// What says which program it is.
fn identity(property: &str) -> Option<glib::Variant> {
    Some(match property {
        "CanQuit" | "HasTrackList" => false.to_variant(),
        "CanRaise" => true.to_variant(),
        "Identity" => "Confluence".to_variant(),
        "DesktopEntry" => APP_ID.to_variant(),
        "SupportedUriSchemes" | "SupportedMimeTypes" => Vec::<String>::new().to_variant(),
        _ => return None,
    })
}

/// Those of `now` that are not the same in `before`.
fn changes(before: &Properties, now: &Properties) -> Properties {
    now.iter().filter(|entry| !before.contains(entry)).cloned().collect()
}

pub struct Mpris {
    connection: gio::DBusConnection,
    player: Weak<Player>,
    raise: Box<dyn Fn()>,
    /// While something is loaded: the objects on the bus and the name.
    published: RefCell<Option<(Vec<gio::RegistrationId>, gio::OwnerId)>>,
    told: RefCell<Properties>,
    jumps: Cell<u32>,
    me: Weak<Mpris>,
}

/// Publishes a player on the bus of `connection`. `raise` brings the window
/// up.
pub fn publish(connection: gio::DBusConnection, player: &Rc<Player>, raise: impl Fn() + 'static) {
    let this = Rc::new_cyclic(|me| Mpris {
        connection,
        player: Rc::downgrade(player),
        raise: Box::new(raise),
        published: RefCell::new(None),
        told: RefCell::new(Vec::new()),
        jumps: Cell::new(0),
        me: me.clone(),
    });
    // The player keeps this for as long as it lives itself.
    player.listen(move |state| {
        this.follow(state);
        true
    });
}

impl Mpris {
    fn follow(&self, state: &PlayState) {
        let now = properties(state);
        if state.track.is_none() {
            self.told.replace(now);
            self.withdraw();
            return;
        }
        if self.published.borrow().is_none() {
            // Whoever looks at the new name asks for everything.
            self.told.replace(now);
            self.jumps.set(state.jumps);
            self.appear();
            return;
        }
        let changed = changes(&self.told.borrow(), &now);
        self.told.replace(now);
        if !changed.is_empty() {
            let map = glib::VariantDict::new(None);
            for (name, value) in &changed {
                map.insert_value(name, value);
            }
            let body = glib::Variant::tuple_from_iter([PLAYER.to_variant(), map.end(), Vec::<String>::new().to_variant()]);
            self.emit("org.freedesktop.DBus.Properties", "PropertiesChanged", &body);
        }
        if self.jumps.replace(state.jumps) != state.jumps {
            self.emit(PLAYER, "Seeked", &(micros(state.position_ms),).to_variant());
        }
    }

    fn emit(&self, interface: &str, signal: &str, body: &glib::Variant) {
        if let Err(e) = self.connection.emit_signal(None, PATH, interface, signal, Some(body)) {
            log::warn!("[mpris] {signal}: {e}");
        }
    }

    fn appear(&self) {
        let node = match gio::DBusNodeInfo::for_xml(INTERFACES) {
            Ok(node) => node,
            Err(e) => return log::error!("[mpris] {e}"),
        };
        let mut objects = Vec::new();
        for name in [ROOT, PLAYER] {
            let Some(interface) = node.lookup_interface(name) else { continue };
            let (called, asked, set) = (self.me.clone(), self.me.clone(), self.me.clone());
            let object = self
                .connection
                .register_object(PATH, &interface)
                .method_call(move |_, _, _, _, method, arguments, invocation| {
                    if let Some(this) = called.upgrade() {
                        this.call(method, &arguments);
                    }
                    invocation.return_value(None);
                })
                .property(move |_, _, _, _, property| {
                    let value = asked.upgrade().and_then(|this| this.property(property));
                    value.unwrap_or_else(|| false.to_variant())
                })
                .set_property(move |_, _, _, _, property, value| {
                    let player = set.upgrade().and_then(|this| this.player.upgrade());
                    match (player, value.get::<f64>()) {
                        // One not offered here becomes the closest that is.
                        (Some(player), Some(rate)) if property == "Rate" && rate > 0.0 => {
                            player.choose_speed((rate * 100.0).min(1000.0) as u32);
                            true
                        }
                        _ => false,
                    }
                })
                .build();
            match object {
                Ok(id) => objects.push(id),
                Err(e) => log::warn!("[mpris] {name}: {e}"),
            }
        }
        let owner = gio::bus_own_name_on_connection(
            &self.connection,
            &format!("{ROOT}.{}", confluence_core::FLATPAK_ID.unwrap_or("confluence")),
            gio::BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, name| log::warn!("[mpris] the name {name} is taken"),
        );
        *self.published.borrow_mut() = Some((objects, owner));
    }

    fn withdraw(&self) {
        let Some((objects, owner)) = self.published.borrow_mut().take() else { return };
        gio::bus_unown_name(owner);
        for object in objects {
            if let Err(e) = self.connection.unregister_object(object) {
                log::warn!("[mpris] {e}");
            }
        }
    }

    fn property(&self, property: &str) -> Option<glib::Variant> {
        let player = self.player.upgrade()?;
        if property == "Position" {
            return Some(micros(player.position_ms()).to_variant());
        }
        identity(property).or_else(|| properties(&player.state()).into_iter().find(|(name, _)| *name == property).map(|p| p.1))
    }

    fn call(&self, method: &str, arguments: &glib::Variant) {
        let Some(player) = self.player.upgrade() else { return };
        let to_ms = |i: usize| arguments.try_child_value(i).and_then(|v| v.get::<i64>()).map(|us| us / 1000);
        match method {
            "Raise" => (self.raise)(),
            "Next" => player.next(),
            "Previous" => player.previous(),
            "Pause" => player.pause(),
            "PlayPause" => player.toggle(),
            "Stop" => player.stop(),
            "Play" => player.resume(),
            "Seek" => {
                if let Some(by) = to_ms(0) {
                    player.seek_to((player.position_ms() as i64).saturating_add(by));
                }
            }
            "SetPosition" => {
                let state = player.state();
                // One for a track that has ended meanwhile, or outside of
                // it, is to be ignored.
                let of = arguments.try_child_value(0).and_then(|v| v.str().map(str::to_string));
                let same = of.as_deref() == Some(track_path(state.track.as_ref()).as_str());
                if let Some(to) = to_ms(1).filter(|to| same && (0..=state.duration_ms as i64).contains(to)) {
                    player.seek_to(to);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::tr;
    use confluence_core::model::*;

    fn track(kind: MediaKind, file_name: Option<&str>) -> Track {
        Track::of(&Message {
            account: "demo-1".into(),
            chat: "media".into(),
            id: "m-voice-1".into(),
            sender_name: "Ana".into(),
            content: Content::Media(Media { kind, file_name: file_name.map(str::to_string), ..Default::default() }),
            ..Default::default()
        })
        .unwrap()
    }

    fn text(all: &Properties, name: &str) -> String {
        all.iter().find(|p| p.0 == name).unwrap().1.get().unwrap()
    }

    fn flag(all: &Properties, name: &str) -> bool {
        all.iter().find(|p| p.0 == name).unwrap().1.get().unwrap()
    }

    fn metadata(all: &Properties) -> glib::VariantDict {
        glib::VariantDict::new(Some(&all.iter().find(|p| p.0 == "Metadata").unwrap().1))
    }

    #[test]
    fn the_properties_follow_the_player() {
        let mut state = PlayState { track: Some(track(MediaKind::Voice, None)), playing: true, duration_ms: 7000, speed: 150, ..PlayState::default() };
        let playing = properties(&state);
        assert_eq!(text(&playing, "PlaybackStatus"), "Playing");
        assert_eq!(playing.iter().find(|p| p.0 == "Rate").unwrap().1.get::<f64>(), Some(1.5));
        assert!(flag(&playing, "CanSeek") && flag(&playing, "CanPause") && flag(&playing, "CanGoPrevious"));
        assert!(!flag(&playing, "CanGoNext"));
        let about = metadata(&playing);
        assert_eq!(about.lookup::<String>("xesam:title").unwrap(), Some(trf("Voice message from {}", "Ana")));
        assert_eq!(about.lookup::<i64>("mpris:length").unwrap(), Some(7_000_000));

        // Only what is different is told.
        state.playing = false;
        state.has_next = true;
        let paused = properties(&state);
        assert_eq!(text(&paused, "PlaybackStatus"), "Paused");
        assert_eq!(changes(&playing, &paused).iter().map(|p| p.0).collect::<Vec<_>>(), ["PlaybackStatus", "CanGoNext"]);
        assert!(changes(&paused, &paused).is_empty());

        // The next one is still on its way.
        state.waiting = true;
        assert!(!flag(&properties(&state), "CanSeek"));
    }

    #[test]
    fn nothing_loaded_is_a_player_that_stopped() {
        let none = properties(&PlayState::default());
        assert_eq!(text(&none, "PlaybackStatus"), "Stopped");
        assert!(!flag(&none, "CanPlay") && !flag(&none, "CanSeek") && !flag(&none, "CanGoPrevious"));
        let about = metadata(&none);
        assert_eq!(about.lookup_value("mpris:trackid", None).unwrap().str(), Some(NO_TRACK));
        assert!(!about.contains("xesam:title") && !about.contains("mpris:length"));
    }

    #[test]
    fn the_title_is_whose_voice_it_is_or_the_name_of_the_file() {
        assert_eq!(title(&track(MediaKind::Voice, Some("PTT-1.ogg"))), trf("Voice message from {}", "Ana"));
        assert_eq!(title(&track(MediaKind::Audio, Some("Tone.wav"))), "Tone.wav");
        let mut own = track(MediaKind::Voice, None);
        own.outgoing = true;
        assert_eq!(title(&own), tr("Voice message"));
        let mut nobody = track(MediaKind::Voice, None);
        nobody.title.clear();
        assert_eq!(title(&nobody), tr("Voice message"));
    }

    #[test]
    fn any_message_has_a_path_of_its_own() {
        let odd = |id: &str| {
            let mut track = track(MediaKind::Voice, None);
            track.key = ("a".into(), "!room:x.org".into(), id.into());
            track
        };
        let (one, two) = (track_path(Some(&odd("$é/1"))), track_path(Some(&odd("$é_1"))));
        assert_ne!(one, two);
        assert!(one.as_str().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'/'));
        assert_eq!(track_path(None).as_str(), NO_TRACK);
    }

    #[test]
    fn the_program_says_who_it_is() {
        assert_eq!(identity("Identity").unwrap().str(), Some("Confluence"));
        assert_eq!(identity("DesktopEntry").unwrap().str(), Some(APP_ID));
        assert_eq!(identity("CanRaise").unwrap().get::<bool>(), Some(true));
        assert!(identity("PlaybackStatus").is_none());
    }
}
