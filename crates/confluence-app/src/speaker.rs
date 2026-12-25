//! The loudspeaker of a phone, for calls. The phone's own call-audio service
//! moves the sound between it and the earpiece; a desktop has no such thing.

use std::time::Duration;

use anyhow::{Result, ensure};
use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib;

/// Its name on the bus, which is also that of its interface.
const NAME: &str = "org.mobian_project.CallAudio";
const PATH: &str = "/org/mobian_project/CallAudio";
const STATE: &str = "SpeakerState";
/// What `SpeakerState` says of a loudspeaker that is on: 0 is off, and 255
/// that it is not known.
const ON: u32 = 1;
const PATIENCE: Duration = Duration::from_secs(5);

/// The service, once it answered.
#[derive(Clone)]
pub struct Speaker(gio::DBusProxy);

impl Speaker {
    /// `None` where there is no such service, or it says nothing.
    pub async fn find() -> Option<Speaker> {
        let proxy = gio::DBusProxy::for_bus_future(gio::BusType::Session, gio::DBusProxyFlags::NONE, None, NAME, PATH, NAME);
        let proxy = glib::future_with_timeout(PATIENCE, proxy).await.ok()?.ok()?;
        let speaker = Speaker(proxy);
        speaker.is_on().map(|_| speaker)
    }

    /// Whether the sound goes to it, as the service says. `None` when the
    /// service is gone.
    pub fn is_on(&self) -> Option<bool> {
        self.0.name_owner()?;
        Some(self.0.cached_property(STATE)?.get::<u32>()? == ON)
    }

    pub fn on_change(&self, f: impl Fn() + 'static) {
        self.0.connect_local("g-properties-changed", false, move |_| {
            f();
            None
        });
    }

    /// Has the sound go to the loudspeaker, or back to the earpiece.
    pub async fn turn(&self, on: bool) -> Result<()> {
        let answer = self.0.call_future("EnableSpeaker", Some(&(on,).to_variant()), gio::DBusCallFlags::NONE, PATIENCE.as_millis() as i32);
        let done = answer.await?.get::<(bool,)>().is_some_and(|(done,)| done);
        ensure!(done, "the call-audio service did not do it");
        Ok(())
    }
}
