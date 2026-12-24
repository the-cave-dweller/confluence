//! A video that plays inside the window. GStreamer decodes it and every
//! picture becomes a texture; no element of its own for the toolkit is
//! needed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use gst::prelude::*;
use gst_video::VideoFrameExt;
use gtk::{gdk, glib};

use crate::audio;

const REPORT_EVERY: Duration = Duration::from_millis(200);
/// Shortest time between two seeks while a finger drags the position.
const SEEK_EVERY: Duration = Duration::from_millis(150);

/// Why a video does not play.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trouble {
    /// GStreamer has nothing that reads this kind of video.
    Decoder,
    Other,
}

/// A picture of the video and the size it is to be shown at.
struct Shown {
    texture: gdk::Texture,
    width: f64,
    height: f64,
}

pub struct Clip {
    playbin: gst::Element,
    playing: Cell<bool>,
    /// It came to its end: playing again starts over.
    ended: Cell<bool>,
    muted: Cell<bool>,
    trouble: Cell<Option<Trouble>>,
    position_ms: Cell<u64>,
    duration_ms: Cell<u64>,
    sought: Cell<Option<Instant>>,
    on_change: Box<dyn Fn(&Clip)>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
}

/// The picture of a sample, without copying it.
fn shown(sample: &gst::Sample) -> Option<Shown> {
    let info = gst_video::VideoInfo::from_caps(sample.caps()?).ok()?;
    let frame = gst_video::VideoFrame::from_buffer_readable(sample.buffer_owned()?, &info).ok()?;
    let stride = frame.plane_stride()[0] as usize;
    let (width, height) = (frame.width(), frame.height());
    let bytes = glib::Bytes::from_owned(Pixels(frame));
    // Nothing of a video is see-through, so its alpha needs no work.
    let texture = gdk::MemoryTexture::new(width as i32, height as i32, gdk::MemoryFormat::R8g8b8a8Premultiplied, &bytes, stride);
    // The pixels of some videos are not square.
    let par = info.par();
    let square = if par.denom() > 0 && par.numer() > 0 { par.numer() as f64 / par.denom() as f64 } else { 1.0 };
    Some(Shown { texture: texture.upcast(), width: width as f64 * square, height: height as f64 })
}

struct Pixels(gst_video::VideoFrame<gst_video::video_frame::Readable>);

impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] {
        self.0.plane_data(0).unwrap_or(&[])
    }
}

/// Whether what GStreamer misses is what draws the pictures. A video whose
/// sound alone cannot be read still plays. `message` is the name of what an
/// element told, and `format` that of the stream it is about.
fn misses_pictures(message: &str, format: Option<&str>) -> bool {
    message == "missing-plugin" && !format.is_some_and(|format| format.starts_with("audio/"))
}

fn trouble_of(error: &glib::Error) -> Trouble {
    let missing = error.matches(gst::CoreError::MissingPlugin) || error.matches(gst::StreamError::CodecNotFound);
    if missing { Trouble::Decoder } else { Trouble::Other }
}

impl Clip {
    /// Opens a file. Its pictures go to `on_picture`, with the size they are
    /// to have; `on_change` hears of everything else.
    pub fn open(
        path: &str,
        play: bool,
        on_picture: impl Fn(&gdk::Texture, f64, f64) + 'static,
        on_change: impl Fn(&Clip) + 'static,
    ) -> Result<Rc<Clip>> {
        let playbin = gst::ElementFactory::make("playbin").build()?;
        // Phones film lying down and say by how much to turn it.
        if let Ok(turn) = gst::parse::bin_from_description("videoconvert ! videoflip video-direction=auto", true) {
            playbin.set_property("video-filter", &turn);
        }
        if let Some(sink) = audio::audio_sink() {
            playbin.set_property("audio-sink", &sink);
        }
        let caps = gst::Caps::builder("video/x-raw").field("format", "RGBA").build();
        let sink = gst_app::AppSink::builder().caps(&caps).sync(true).max_buffers(2).drop(true).build();
        let (tx, rx) = async_channel::bounded::<Shown>(2);
        let send = move |sample: Result<gst::Sample, glib::BoolError>| {
            let sample = sample.map_err(|_| gst::FlowError::Eos)?;
            if let Some(picture) = shown(&sample) {
                // A busy main loop drops pictures instead of queueing them.
                let _ = tx.try_send(picture);
            }
            Ok(gst::FlowSuccess::Ok)
        };
        let first = send.clone();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_preroll(move |sink| first(sink.pull_preroll()))
                .new_sample(move |sink| send(sink.pull_sample()))
                .build(),
        );
        playbin.set_property("video-sink", &sink);
        playbin.set_property("uri", glib::filename_to_uri(path, None)?.as_str());

        let clip = Rc::new(Clip {
            playbin,
            playing: Cell::new(play),
            ended: Cell::new(false),
            muted: Cell::new(false),
            trouble: Cell::new(None),
            position_ms: Cell::new(0),
            duration_ms: Cell::new(0),
            sought: Cell::new(None),
            on_change: Box::new(on_change),
            watch: RefCell::new(None),
        });
        glib::spawn_future_local(async move {
            while let Ok(picture) = rx.recv().await {
                on_picture(&picture.texture, picture.width, picture.height);
            }
        });
        let bus = clip.playbin.bus().ok_or_else(|| anyhow!("the video has no bus"))?;
        let weak = Rc::downgrade(&clip);
        let guard = bus.add_watch_local(move |_, message| {
            let Some(clip) = weak.upgrade() else { return glib::ControlFlow::Break };
            clip.heard(message);
            glib::ControlFlow::Continue
        })?;
        *clip.watch.borrow_mut() = Some(guard);
        clip.playbin.set_state(if play { gst::State::Playing } else { gst::State::Paused })?;
        let weak = Rc::downgrade(&clip);
        glib::timeout_add_local(REPORT_EVERY, move || {
            let Some(clip) = weak.upgrade() else { return glib::ControlFlow::Break };
            if clip.playing.get() && clip.sought.get().is_none() {
                clip.look();
                (clip.on_change)(&clip);
            }
            glib::ControlFlow::Continue
        });
        Ok(clip)
    }

    fn heard(&self, message: &gst::Message) {
        match message.view() {
            gst::MessageView::Eos(_) => {
                self.playing.set(false);
                self.ended.set(true);
                self.position_ms.set(self.duration_ms.get());
            }
            gst::MessageView::AsyncDone(_) => self.look(),
            gst::MessageView::Element(element) => {
                let Some(told) = element.structure() else { return };
                let caps = told.get::<gst::Caps>("detail").ok();
                let format = caps.as_ref().and_then(|caps| caps.structure(0)).map(|stream| stream.name().as_str());
                if !misses_pictures(told.name(), format) {
                    return;
                }
                log::warn!("[viewer] a decoder is missing: {told:?}");
                self.give_up(Trouble::Decoder);
            }
            gst::MessageView::Error(e) => {
                log::warn!("[viewer] the video does not play: {}", e.error());
                // The first message says more than those that follow from it.
                if self.trouble.get().is_none() {
                    self.give_up(trouble_of(&e.error()));
                }
            }
            _ => return,
        }
        (self.on_change)(self);
    }

    fn give_up(&self, trouble: Trouble) {
        self.trouble.set(Some(trouble));
        self.playing.set(false);
        let _ = self.playbin.set_state(gst::State::Null);
    }

    fn look(&self) {
        if let Some(length) = self.playbin.query_duration::<gst::ClockTime>() {
            self.duration_ms.set(length.mseconds());
        }
        if let Some(position) = self.playbin.query_position::<gst::ClockTime>() {
            self.position_ms.set(position.mseconds());
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing.get()
    }

    pub fn is_muted(&self) -> bool {
        self.muted.get()
    }

    pub fn trouble(&self) -> Option<Trouble> {
        self.trouble.get()
    }

    pub fn position_ms(&self) -> u64 {
        self.position_ms.get()
    }

    pub fn duration_ms(&self) -> u64 {
        self.duration_ms.get()
    }

    pub fn play(&self, playing: bool) {
        if self.trouble.get().is_some() || self.playing.replace(playing) == playing {
            return;
        }
        if playing && self.ended.replace(false) {
            self.go(0, true);
        }
        let state = if playing { gst::State::Playing } else { gst::State::Paused };
        if let Err(e) = self.playbin.set_state(state) {
            log::warn!("[viewer] {e}");
        }
        (self.on_change)(self);
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.set(muted);
        self.playbin.set_property("mute", muted);
        (self.on_change)(self);
    }

    fn go(&self, to_ms: u64, exact: bool) {
        let how = if exact { gst::SeekFlags::ACCURATE } else { gst::SeekFlags::KEY_UNIT };
        if let Err(e) = self.playbin.seek_simple(gst::SeekFlags::FLUSH | how, gst::ClockTime::from_mseconds(to_ms)) {
            log::warn!("[viewer] seeking: {e}");
        }
        self.position_ms.set(to_ms);
    }

    /// Goes to a part of its length; while a finger holds the position, only
    /// now and then and to the nearest place that is quick to show.
    pub fn seek(&self, fraction: f64, held: bool) {
        if self.trouble.get().is_some() || self.duration_ms.get() == 0 {
            return;
        }
        let to = (self.duration_ms.get() as f64 * fraction.clamp(0.0, 1.0)) as u64;
        self.ended.set(false);
        if !held {
            self.go(to, true);
            self.sought.set(None);
        } else if self.sought.get().is_none_or(|last| last.elapsed() >= SEEK_EVERY) {
            self.go(to, false);
            self.sought.set(Some(Instant::now()));
        } else {
            self.position_ms.set(to);
        }
        (self.on_change)(self);
    }

    /// Goes forward or back by some time.
    pub fn skip(&self, by_ms: i64) {
        if self.duration_ms.get() > 0 {
            self.look();
            let to = (self.position_ms.get() as i64 + by_ms).max(0) as f64;
            self.seek(to / self.duration_ms.get() as f64, false);
        }
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_decoder_is_told_from_other_troubles() {
        let error = |what: gst::StreamError| glib::Error::new(what, "x");
        assert_eq!(trouble_of(&error(gst::StreamError::CodecNotFound)), Trouble::Decoder);
        assert_eq!(trouble_of(&glib::Error::new(gst::CoreError::MissingPlugin, "x")), Trouble::Decoder);
        assert_eq!(trouble_of(&error(gst::StreamError::Decode)), Trouble::Other);
        assert_eq!(trouble_of(&glib::Error::new(gst::ResourceError::NotFound, "x")), Trouble::Other);
    }

    #[test]
    fn a_video_without_its_sound_still_plays() {
        assert!(misses_pictures("missing-plugin", Some("video/x-h264")));
        assert!(!misses_pictures("missing-plugin", Some("audio/mpeg")));
        assert!(misses_pictures("missing-plugin", None));
        assert!(!misses_pictures("redirect", None));
    }
}
