//! The cameras of the machine: which there are, where each one faces, and
//! which one a call uses. Listing them opens none.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc;

use anyhow::{Context, Result};
use confluence_core::model::CallSettings;
use gst::prelude::*;
use gtk::glib;
use serde::Deserialize;

/// A pipeline description that stands for the only camera there is.
const ONE: &str = "CONFLUENCE_CAMERA";
/// A JSON array of cameras that stands for the whole list, for tests.
const ALL: &str = "CONFLUENCE_CAMERAS";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Facing {
    /// The user, who looks at the screen.
    Front,
    /// Away from the user.
    Back,
    /// A camera beside the machine, or one that does not say.
    #[default]
    Other,
}

/// Where the pictures of a camera come from.
#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    /// The description of a pipeline.
    Described(String),
    Device {
        device: gst::Device,
        /// It gives JPEG pictures only.
        jpeg: bool,
    },
}

#[derive(Clone, PartialEq, Debug)]
pub struct Camera {
    /// The same every time, also in the settings.
    pub id: String,
    pub name: String,
    pub facing: Facing,
    pub source: Source,
}

/// What a device of the system says about itself.
#[derive(Clone, Default, Debug)]
struct Seen {
    name: String,
    class: String,
    /// The kinds of what it gives, such as `video/x-raw`.
    caps: Vec<String>,
    properties: BTreeMap<String, String>,
}

impl Seen {
    fn of(device: &gst::Device) -> Seen {
        let caps = device.caps().map(|caps| caps.iter().map(|kind| kind.name().to_string()).collect());
        let text = |properties: gst::Structure| {
            let of = |(name, value): (&glib::GStr, &glib::SendValue)| Some((name.to_string(), value.get::<String>().ok()?));
            properties.iter().filter_map(of).collect()
        };
        Seen {
            name: device.display_name().to_string(),
            class: device.device_class().to_string(),
            caps: caps.unwrap_or_default(),
            properties: device.properties().map(text).unwrap_or_default(),
        }
    }

    fn property(&self, name: &str) -> Option<&str> {
        self.properties.get(name).map(String::as_str).filter(|value| !value.is_empty())
    }

    fn gives(&self, caps: &str) -> bool {
        self.caps.iter().any(|kind| kind == caps)
    }

    /// Whether pictures come out of it. Converters of the processor and
    /// placeholders are listed as sources of video too.
    fn is_camera(&self) -> bool {
        let is = |word: &str| self.class.split('/').any(|part| part == word);
        is("Video") && is("Source") && (self.gives("video/x-raw") || self.gives("image/jpeg"))
    }

    /// Whether it is told by PipeWire, and not by the kernel.
    fn is_shared(&self) -> bool {
        self.property("node.name").is_some() || self.property("object.path").is_some()
    }

    /// The file of the device in `/dev`.
    fn path(&self) -> Option<&str> {
        self.property("api.v4l2.path").or_else(|| self.property("device.path"))
    }

    fn id(&self) -> String {
        let own = self.property("node.name").or_else(|| self.property("object.path")).or_else(|| self.path());
        own.unwrap_or(&self.name).to_string()
    }

    fn facing(&self) -> Facing {
        match self.property("api.libcamera.location") {
            Some("front") => Facing::Front,
            Some("back") => Facing::Back,
            Some("external") => Facing::Other,
            _ => facing_of(&self.name),
        }
    }
}

/// Where a camera of this name faces.
fn facing_of(name: &str) -> Facing {
    let name = name.to_lowercase();
    let has = |words: &[&str]| name.split(|c: char| !c.is_alphanumeric()).any(|part| words.contains(&part));
    if has(&["front", "user", "selfie", "frontal"]) {
        Facing::Front
    } else if has(&["back", "rear", "environment", "trasera"]) {
        Facing::Back
    } else {
        Facing::Other
    }
}

/// An id to sort by, in which `camera10` comes after `camera9`.
fn in_order(id: &str) -> String {
    let (mut out, mut digits) = (String::new(), String::new());
    for c in id.chars().chain(['\0']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            out.push_str(&format!("{digits:0>12}"));
            digits.clear();
        }
        out.push(c);
    }
    out
}

/// The cameras among some devices, each once and in the order of their ids.
/// PipeWire and the kernel both tell of the same camera: the one of PipeWire
/// is kept, which also works where the device itself is out of reach.
fn cameras_of<T>(devices: Vec<(Seen, T)>, source: impl Fn(&Seen, T) -> Source) -> Vec<Camera> {
    let found: Vec<(Seen, T)> = devices.into_iter().filter(|(seen, _)| seen.is_camera()).collect();
    let shared: Vec<Seen> = found.iter().filter(|(seen, _)| seen.is_shared()).map(|(seen, _)| seen.clone()).collect();
    let twice = |seen: &Seen| {
        let same = |other: &Seen| other.name == seen.name || (seen.path().is_some() && seen.path() == other.path());
        !seen.is_shared() && shared.iter().any(same)
    };
    let mut cameras: Vec<Camera> = Vec::new();
    for (seen, of) in found {
        let id = seen.id();
        if twice(&seen) || cameras.iter().any(|camera| camera.id == id) {
            continue;
        }
        cameras.push(Camera { id, name: seen.name.clone(), facing: seen.facing(), source: source(&seen, of) });
    }
    cameras.sort_by_key(|camera| in_order(&camera.id));
    cameras
}

/// The camera a call starts with: the one the user chose for that, else the
/// one used last, else the first one that faces the user, else the first.
pub fn starting<'a>(cameras: &'a [Camera], settings: &CallSettings) -> Option<&'a Camera> {
    let of = |id: &str| cameras.iter().find(|camera| camera.id == id);
    of(&settings.camera)
        .or_else(|| of(settings.last_camera.as_deref()?))
        .or_else(|| cameras.iter().find(|camera| camera.facing == Facing::Front))
        .or_else(|| cameras.first())
}

/// The camera a tap on the button goes to: from one that faces the user to
/// one that faces away, `back` when it is there, and the other way round.
/// Where the cameras do not say how they face, it is the next of the list.
pub fn other<'a>(cameras: &'a [Camera], current: &str, back: Option<&str>) -> Option<&'a Camera> {
    let at = cameras.iter().position(|camera| camera.id == current);
    let Some(at) = at else { return cameras.first() };
    let facing = |facing: Facing| cameras.iter().filter(move |camera| camera.facing == facing);
    let across = match cameras[at].facing {
        Facing::Front => facing(Facing::Back).find(|camera| Some(camera.id.as_str()) == back).or_else(|| facing(Facing::Back).next()),
        Facing::Back => facing(Facing::Front).next(),
        Facing::Other => None,
    };
    across.or_else(|| cameras.get((at + 1) % cameras.len())).filter(|camera| camera.id != current)
}

/// Quarter turns to give the pictures of a camera, clockwise.
pub fn turns(settings: &CallSettings, camera: &str) -> u8 {
    settings.rotation.get(camera).copied().unwrap_or(0) % 4
}

/// What to tell the service once a camera started in a call, whether the call
/// began with it or the user went over to it. The one that calls start with is
/// another setting, and stays.
pub fn used(camera: &str) -> serde_json::Value {
    serde_json::json!({ "calls": { "last_camera": camera } })
}

/// What to tell the service once the user turned the pictures of a camera.
pub fn turned(camera: &str, turns: u8) -> serde_json::Value {
    let turns = match turns % 4 {
        // As one that was never turned.
        0 => serde_json::Value::Null,
        turns => turns.into(),
    };
    serde_json::json!({ "calls": { "rotation": { camera: turns } } })
}

/// A camera as the environment gives it.
#[derive(Deserialize)]
struct Given {
    id: String,
    name: String,
    #[serde(default)]
    facing: String,
    source: String,
}

/// The cameras the environment gives instead of those of the system. With
/// any of its two variables the system is not asked at all.
fn given(one: Option<&str>, all: Option<&str>) -> Option<Vec<Camera>> {
    if let Some(source) = one {
        let source = source.to_string();
        return Some(vec![Camera { id: ONE.into(), name: source.clone(), facing: Facing::Other, source: Source::Described(source) }]);
    }
    let cameras: Vec<Given> = serde_json::from_str(all?).unwrap_or_else(|e| {
        log::error!("[cameras] {ALL} cannot be read: {e}");
        Vec::new()
    });
    let camera = |given: Given| {
        let facing = match given.facing.as_str() {
            "front" => Facing::Front,
            "back" => Facing::Back,
            _ => Facing::Other,
        };
        Camera { id: given.id, name: given.name, facing, source: Source::Described(given.source) }
    };
    Some(cameras.into_iter().map(camera).collect())
}

fn from_environment() -> Option<Vec<Camera>> {
    let (one, all) = (std::env::var(ONE).ok(), std::env::var(ALL).ok());
    given(one.as_deref(), all.as_deref())
}

/// What tells of the cameras of the system. It does nothing until started.
fn monitor() -> gst::DeviceMonitor {
    log::info!("[cameras] asking the system for its cameras");
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Video/Source"), None);
    monitor
}

fn listed(monitor: &gst::DeviceMonitor) -> Vec<Camera> {
    let devices = monitor.devices().into_iter().map(|device| (Seen::of(&device), device)).collect();
    let cameras = cameras_of(devices, |seen, device| Source::Device { device, jpeg: !seen.gives("video/x-raw") });
    let names: Vec<&str> = cameras.iter().map(|camera| camera.id.as_str()).collect();
    log::info!("[cameras] found: {}", if names.is_empty() { "none".into() } else { names.join(", ") });
    cameras
}

/// The cameras there are now. The system is asked once and left alone.
pub async fn list() -> Vec<Camera> {
    if let Some(cameras) = from_environment() {
        return cameras;
    }
    // Some of what tells of them takes its time to answer.
    let looked = gtk::gio::spawn_blocking(|| {
        let monitor = monitor();
        monitor.start().context("asking the system for its cameras")?;
        let cameras = listed(&monitor);
        monitor.stop();
        anyhow::Ok(cameras)
    });
    match looked.await {
        Ok(Ok(cameras)) => return cameras,
        Ok(Err(e)) => log::warn!("[cameras] {e:#}"),
        Err(_) => log::warn!("[cameras] looking for them failed"),
    }
    Vec::new()
}

/// Knows the cameras there are, also when one comes or goes, until it is
/// dropped.
pub struct Watch {
    cameras: Rc<RefCell<Vec<Camera>>>,
    ready: Rc<Cell<bool>>,
    _bus: Option<gst::bus::BusWatchGuard>,
    /// Ends the watch when it goes.
    _open: Option<mpsc::Sender<()>>,
}

impl Watch {
    /// `changed` is called once they are known, and at each change. Where the
    /// environment gives them they are known at once and it never is.
    pub fn new(changed: impl Fn() + 'static) -> Watch {
        if let Some(cameras) = from_environment() {
            return Watch { cameras: Rc::new(RefCell::new(cameras)), ready: Rc::new(Cell::new(true)), _bus: None, _open: None };
        }
        let (cameras, ready): (Rc<RefCell<Vec<Camera>>>, Rc<Cell<bool>>) = Default::default();
        let monitor = monitor();
        let look: Rc<dyn Fn()> = {
            let (monitor, cameras, ready) = (monitor.clone(), Rc::downgrade(&cameras), Rc::downgrade(&ready));
            Rc::new(move || {
                let (Some(cameras), Some(ready)) = (cameras.upgrade(), ready.upgrade()) else { return };
                let now = listed(&monitor);
                if !ready.replace(true) || *cameras.borrow() != now {
                    *cameras.borrow_mut() = now;
                    changed();
                }
            })
        };
        let (again, started) = (look.clone(), ready.clone());
        let bus = monitor.bus().add_watch_local(move |_, message| {
            use gst::MessageView::{DeviceAdded, DeviceRemoved};
            // Those that were there from the start come by here as well.
            if started.get() && matches!(message.view(), DeviceAdded(_) | DeviceRemoved(_)) {
                again();
            }
            glib::ControlFlow::Continue
        });
        let (open, gone) = mpsc::channel::<()>();
        let (tx, rx) = async_channel::bounded(1);
        // Started and stopped on one thread, which neither has to hurry.
        std::thread::spawn(move || {
            if let Err(e) = monitor.start() {
                log::warn!("[cameras] the system does not tell of its cameras: {e}");
            }
            let _ = tx.try_send(());
            let _ = gone.recv();
            monitor.stop();
        });
        glib::spawn_future_local(async move {
            if rx.recv().await.is_ok() {
                look();
            }
        });
        let bus = bus.inspect_err(|e| log::warn!("[cameras] changes will not be noticed: {e}")).ok();
        Watch { cameras, ready, _bus: bus, _open: Some(open) }
    }

    /// Whether it is known yet which there are.
    pub fn is_ready(&self) -> bool {
        self.ready.get()
    }

    pub fn cameras(&self) -> Vec<Camera> {
        self.cameras.borrow().clone()
    }
}

/// The part of a pipeline that gives the pictures of a camera.
pub fn element(camera: &Camera) -> Result<gst::Element> {
    Ok(match &camera.source {
        Source::Described(source) => gst::parse::bin_from_description(source, true)?.upcast(),
        Source::Device { device, jpeg: false } => device.create_element(None)?,
        Source::Device { device, jpeg: true } => {
            let (source, decoder) = (device.create_element(None)?, gst::ElementFactory::make("jpegdec").build()?);
            let bin = gst::Bin::new();
            bin.add_many([&source, &decoder])?;
            source.link(&decoder)?;
            let out = decoder.static_pad("src").context("the decoder gives nothing")?;
            bin.add_pad(&gst::GhostPad::with_target(&out)?)?;
            bin.upcast()
        }
    })
}

/// What a camera is, for the log.
pub fn described(camera: &Camera) -> String {
    match &camera.source {
        Source::Described(source) => format!("{} ({source})", camera.id),
        Source::Device { device, .. } => format!("{} ({})", camera.id, device.type_().name()),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn camera(id: &str, facing: Facing) -> Camera {
        Camera { id: id.into(), name: format!("The {id}"), facing, source: Source::Described(id.into()) }
    }

    fn seen(name: &str, caps: &[&str], properties: &[(&str, &str)]) -> Seen {
        Seen {
            name: name.into(),
            class: "Video/Source".into(),
            caps: caps.iter().map(|kind| kind.to_string()).collect(),
            properties: properties.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect(),
        }
    }

    fn sort_out(devices: Vec<Seen>) -> Vec<Camera> {
        cameras_of(devices.into_iter().map(|seen| (seen, ())).collect(), |seen, ()| Source::Described(seen.name.clone()))
    }

    /// What PipeWire tells of the cameras of a phone.
    fn phone() -> Vec<Seen> {
        [(1, "Front Camera", "front"), (2, "Back Camera 2", "back"), (0, "Back Camera 1", "back")]
            .map(|(n, name, location)| {
                let (node, object) = (format!("libcamera_input.camera{n}"), format!("libcamera:camera{n}"));
                seen(name, &["video/x-raw"], &[("node.name", &node), ("object.path", &object), ("api.libcamera.location", location)])
            })
            .to_vec()
    }

    fn ids(cameras: &[Camera]) -> Vec<&str> {
        cameras.iter().map(|camera| camera.id.as_str()).collect()
    }

    #[test]
    fn a_camera_says_where_it_faces() {
        let of = |name: &str, location: &str| {
            let properties = [("api.libcamera.location", location)];
            seen(name, &[], if location.is_empty() { &[] } else { &properties }).facing()
        };
        assert_eq!(of("Camera", "front"), Facing::Front);
        assert_eq!(of("Camera", "back"), Facing::Back);
        assert_eq!(of("Camera", "external"), Facing::Other);
        // What it says counts for more than what it is called.
        assert_eq!(of("Front Camera", "back"), Facing::Back);
        assert_eq!(of("Front Camera", "external"), Facing::Other);
    }

    #[test]
    fn a_name_tells_where_a_camera_faces() {
        for name in ["Front Camera", "camera facing user", "Selfie", "Cámara frontal", "USER-facing"] {
            assert_eq!(facing_of(name), Facing::Front, "{name}");
        }
        for name in ["Back Camera 1", "Rear", "environment", "Cámara trasera"] {
            assert_eq!(facing_of(name), Facing::Back, "{name}");
        }
        // Only whole words count.
        for name in ["HD Webcam C920", "Feedback Cam", "", "Superuser 3000"] {
            assert_eq!(facing_of(name), Facing::Other, "{name}");
        }
    }

    #[test]
    fn a_camera_has_an_id_that_stays() {
        let id = |properties: &[(&str, &str)]| seen("Webcam", &["video/x-raw"], properties).id();
        let all = [("object.path", "libcamera:camera0"), ("node.name", "libcamera_input.camera0"), ("device.path", "/dev/video0")];
        assert_eq!(id(&all), "libcamera_input.camera0");
        assert_eq!(id(&[all[0], all[2]]), "libcamera:camera0");
        assert_eq!(id(&[all[2]]), "/dev/video0");
        assert_eq!(id(&[("node.name", ""), all[2]]), "/dev/video0");
        assert_eq!(id(&[]), "Webcam");
    }

    #[test]
    fn a_camera_told_of_twice_is_listed_once() {
        // The kernel has the same cameras, by the same names.
        let bridge = |n: u8, name: &str| seen(name, &["video/x-raw"], &[("device.path", &format!("/dev/video{n}"))]);
        let mut all = vec![bridge(5, "Back Camera 1"), bridge(6, "Front Camera")];
        all.extend(phone());
        all.push(bridge(7, "Back Camera 2"));
        let cameras = sort_out(all.clone());
        assert_eq!(ids(&cameras), ["libcamera_input.camera0", "libcamera_input.camera1", "libcamera_input.camera2"]);
        assert_eq!(cameras.iter().map(|c| c.facing).collect::<Vec<_>>(), [Facing::Back, Facing::Front, Facing::Back]);
        // By another name, but with the same file.
        let shared = seen("Webcam (V4L2)", &["video/x-raw"], &[("node.name", "v4l2_input.usb"), ("api.v4l2.path", "/dev/video0")]);
        assert_eq!(ids(&sort_out(vec![bridge(0, "Webcam"), shared])), ["v4l2_input.usb"]);
        // Without PipeWire those of the kernel do.
        assert_eq!(ids(&sort_out(all[..2].to_vec())), ["/dev/video5", "/dev/video6"]);
        // Two of the same make are two cameras.
        let twin = |node: &str| seen("Webcam", &["video/x-raw"], &[("node.name", node)]);
        assert_eq!(ids(&sort_out(vec![twin("usb-2"), twin("usb-1"), twin("usb-2")])), ["usb-1", "usb-2"]);
    }

    #[test]
    fn what_gives_no_pictures_is_no_camera() {
        let at = |path: &str, caps: &[&str]| seen(path, caps, &[("device.path", path)]);
        let mut sound = at("/dev/snd", &["video/x-raw"]);
        sound.class = "Audio/Source".into();
        let all = vec![
            at("/dev/video0", &["video/x-h264"]),
            at("/dev/video1", &[]),
            at("/dev/video2", &["video/x-raw", "image/jpeg"]),
            at("/dev/video10", &["image/jpeg"]),
            sound,
        ];
        assert_eq!(ids(&sort_out(all)), ["/dev/video2", "/dev/video10"]);
    }

    #[test]
    fn a_call_starts_with_the_camera_that_was_chosen_or_used() {
        let cameras = [camera("back", Facing::Back), camera("front", Facing::Front), camera("wide", Facing::Back)];
        let of = |cameras: &[Camera], chosen: &str, last: Option<&str>| {
            let settings = CallSettings { camera: chosen.into(), last_camera: last.map(String::from), ..Default::default() };
            starting(cameras, &settings).map(|camera| camera.id.clone())
        };
        let is = |id: &str| Some(id.to_string());
        assert_eq!(of(&cameras, "wide", Some("back")), is("wide"));
        // One that is not there is as none.
        assert_eq!(of(&cameras, "gone", Some("back")), is("back"));
        assert_eq!(of(&cameras, "last", Some("wide")), is("wide"));
        assert_eq!(of(&cameras, "last", Some("gone")), is("front"));
        assert_eq!(of(&cameras, "last", None), is("front"));
        assert_eq!(of(&cameras[..1], "last", None), is("back"));
        assert_eq!(of(&cameras[..1], "gone", Some("front")), is("back"));
        assert_eq!(of(&[camera("a", Facing::Other), camera("b", Facing::Other)], "last", None), is("a"));
        assert_eq!(of(&[], "front", Some("front")), None);
    }

    #[test]
    fn a_tap_goes_to_the_other_side() {
        let of = |cameras: &[Camera], current: &str, back: Option<&str>| other(cameras, current, back).map(|camera| camera.id.clone());
        let is = |id: &str| Some(id.to_string());
        let cameras = [camera("back", Facing::Back), camera("front", Facing::Front), camera("wide", Facing::Back)];
        assert_eq!(of(&cameras[..1], "back", None), None);
        assert_eq!(of(&[], "back", None), None);
        // Two of them take turns.
        assert_eq!(of(&cameras[..2], "back", None), is("front"));
        assert_eq!(of(&cameras[..2], "front", Some("back")), is("back"));
        // With three, the second one at the back only comes when it was the
        // last one used there.
        assert_eq!(of(&cameras, "front", None), is("back"));
        assert_eq!(of(&cameras, "back", Some("back")), is("front"));
        assert_eq!(of(&cameras, "wide", Some("wide")), is("front"));
        assert_eq!(of(&cameras, "front", Some("wide")), is("wide"));
        assert_eq!(of(&cameras, "front", Some("gone")), is("back"));
        // Those of a desktop come one after the other.
        let desk = ["a", "b", "c"].map(|id| camera(id, Facing::Other));
        assert_eq!(["a", "b", "c"].map(|id| of(&desk, id, None)), [is("b"), is("c"), is("a")]);
        assert_eq!(of(&desk[..1], "a", None), None);
        // Nothing across: the next one.
        assert_eq!(of(&[cameras[0].clone(), cameras[2].clone()], "back", None), is("wide"));
        // The one in use was taken away.
        assert_eq!(of(&cameras, "gone", None), is("back"));
    }

    #[test]
    fn a_flip_leaves_the_camera_of_the_settings_alone() {
        let changes = used("libcamera_input.camera1");
        assert_eq!(changes, serde_json::json!({ "calls": { "last_camera": "libcamera_input.camera1" } }));
        assert!(changes["calls"].get("camera").is_none());
    }

    #[test]
    fn each_camera_has_its_turns() {
        let mut settings = CallSettings::default();
        assert_eq!(turns(&settings, "front"), 0);
        settings.rotation.insert("front".into(), 3);
        assert_eq!((turns(&settings, "front"), turns(&settings, "back")), (3, 0));
        assert_eq!(turned("a.b", 2), serde_json::json!({ "calls": { "rotation": { "a.b": 2 } } }));
        // All the way round is as never turned.
        assert_eq!(turned("a.b", 4), serde_json::json!({ "calls": { "rotation": { "a.b": null } } }));
    }

    #[test]
    fn the_environment_can_give_the_cameras() {
        assert_eq!(given(None, None), None);
        let two = r#"[{"id": "f", "name": "Front", "facing": "front", "source": "videotestsrc pattern=ball"},
                      {"id": "u", "name": "USB", "source": "videotestsrc"}]"#;
        let cameras = given(None, Some(two)).unwrap();
        assert_eq!(ids(&cameras), ["f", "u"]);
        assert_eq!((cameras[0].facing, cameras[1].facing), (Facing::Front, Facing::Other));
        assert_eq!(cameras[0].source, Source::Described("videotestsrc pattern=ball".into()));
        // One described by itself is all there is.
        let one = given(Some("videotestsrc"), Some(two)).unwrap();
        assert_eq!((one.len(), &one[0].source), (1, &Source::Described("videotestsrc".into())));
        // What cannot be read is no reason to ask the system.
        assert_eq!(given(None, Some("nonsense")), Some(Vec::new()));
        assert_eq!(given(None, Some("[]")), Some(Vec::new()));
    }
}
