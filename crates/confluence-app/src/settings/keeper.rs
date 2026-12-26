//! The settings in force, and the changes on their way to the service.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::{ServiceStatus, Settings};
use gtk::glib;
use serde_json::Value;

use crate::client::Client;
use crate::explain::explain;
use crate::toasts::Toast;

/// The way to one setting, as in `storage`, `images_days`. In parts: the id of
/// an account may have a dot in it.
pub type Path = Vec<String>;

/// The value at a path.
pub fn value_at<'a>(settings: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(settings, |inside, part| inside.get(part))
}

/// One setting and what it is to be.
#[derive(Clone, PartialEq, Debug)]
pub struct Change {
    path: Path,
    value: Value,
}

impl Change {
    /// What the service is sent: this setting and no other.
    fn alone(&self) -> Value {
        let value = self.value.clone();
        self.path.iter().rev().fold(value, |inside, part| Value::Object([(part.clone(), inside)].into_iter().collect()))
    }

    fn put_in(&self, settings: &mut Value) {
        let mut place = settings;
        for part in &self.path {
            if !place.is_object() {
                *place = Value::Object(Default::default());
            }
            place = &mut place[part.as_str()];
        }
        *place = self.value.clone();
    }
}

/// What the service has, and what the user wants instead and it did not
/// answer yet. The changes go one after the other: the answer to each holds
/// all the settings, and an earlier one would put back what a later one
/// changed.
#[derive(Default)]
struct Choices {
    in_force: Value,
    /// The one the service has to answer.
    asked: Option<Change>,
    waiting: VecDeque<Change>,
}

impl Choices {
    /// What the controls show.
    fn shown(&self) -> Value {
        let mut settings = self.in_force.clone();
        for change in self.asked.iter().chain(&self.waiting) {
            change.put_in(&mut settings);
        }
        settings
    }

    /// The user moved a control. Nothing is to be done when that is what it
    /// showed, as after it was set from here. A setting that is not there is
    /// the one of an account nobody touched, which is on.
    fn want(&mut self, change: Change) -> bool {
        if value_at(&self.shown(), &change.path).unwrap_or(&Value::Bool(true)) == &change.value {
            return false;
        }
        self.waiting.retain(|other| other.path != change.path);
        self.waiting.push_back(change);
        true
    }

    /// The change to send now. Nothing while one waits for its answer.
    fn next(&mut self) -> Option<Change> {
        if self.asked.is_none() {
            self.asked = self.waiting.pop_front();
            return self.asked.clone();
        }
        None
    }

    /// The service answered: with the settings, or that it cannot be, and then
    /// the control goes back to what is in force.
    fn answered(&mut self, settings: Option<Value>) {
        self.asked = None;
        if let Some(settings) = settings {
            self.in_force = settings;
        }
    }
}

/// Follows the settings of the service, and sends it what the user changes.
pub struct Keeper {
    client: Client,
    toast: Toast,
    /// Nothing until the service told them.
    choices: RefCell<Option<Choices>>,
    status: RefCell<ServiceStatus>,
    /// Told when there is something else to show.
    changed: Box<dyn Fn()>,
}

impl Keeper {
    pub fn new(client: Client, toast: Toast, changed: impl Fn() + 'static) -> Rc<Keeper> {
        let (choices, status) = Default::default();
        Rc::new(Keeper { client, toast, choices, status, changed: Box::new(changed) })
    }

    /// The settings as the controls show them.
    pub fn shown(&self) -> Option<Value> {
        self.choices.borrow().as_ref().map(Choices::shown)
    }

    pub fn status(&self) -> ServiceStatus {
        self.status.borrow().clone()
    }

    /// The service told what is in force.
    pub fn told(&self, settings: &Settings, status: ServiceStatus) {
        let settings = serde_json::to_value(settings).unwrap_or_default();
        self.choices.borrow_mut().get_or_insert_default().in_force = settings;
        *self.status.borrow_mut() = status;
        (self.changed)();
    }

    /// Asks for what is in force, of a service that has settings.
    pub fn ask(self: &Rc<Self>) {
        if !self.client.has(feature::SETTINGS) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            match this.client.request(Request::GetSettings).await {
                Ok(Reply::Settings { settings, status }) => this.told(&settings, status),
                Ok(_) => {}
                Err(e) => log::warn!("[ui] asking for the settings: {e:#}"),
            }
        });
    }

    /// The user moved a control.
    pub fn change(self: &Rc<Self>, path: Path, value: Value) {
        let wanted = self.choices.borrow_mut().as_mut().is_some_and(|choices| choices.want(Change { path, value }));
        if wanted {
            self.send();
            (self.changed)();
        }
    }

    fn send(self: &Rc<Self>) {
        let Some(change) = self.choices.borrow_mut().as_mut().and_then(Choices::next) else { return };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let reply = this.client.request(Request::SetSettings { changes: change.alone() }).await;
            let settings = match reply {
                Ok(Reply::Settings { settings, status }) => {
                    *this.status.borrow_mut() = status;
                    serde_json::to_value(settings).ok()
                }
                Ok(_) => None,
                Err(e) => {
                    (this.toast)(explain(&e, "Could not save the settings"));
                    None
                }
            };
            if let Some(choices) = this.choices.borrow_mut().as_mut() {
                choices.answered(settings);
            }
            this.send();
            (this.changed)();
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use confluence_core::ipc::Event;
    use serde_json::json;

    use super::*;
    use crate::client::tests::{Peer, on_a_loop};
    use crate::i18n::tr;

    fn path(parts: &[&str]) -> Path {
        parts.iter().map(|part| part.to_string()).collect()
    }

    /// A service with settings, what follows them, and what was said in
    /// toasts.
    async fn followed() -> (Peer, Rc<Keeper>, Rc<RefCell<Vec<String>>>) {
        let (client, peer) = Peer::meet(&[feature::SETTINGS]).await;
        let said = Rc::new(RefCell::new(Vec::new()));
        let saying = said.clone();
        let keeper = Keeper::new(client.clone(), Rc::new(move |text| saying.borrow_mut().push(text)), || {});
        let weak = Rc::downgrade(&keeper);
        client.on_event(move |event| {
            if let (Event::Settings { settings, status }, Some(keeper)) = (event, weak.upgrade()) {
                keeper.told(&settings, status);
            }
        });
        keeper.told(&Settings::default(), ServiceStatus::default());
        (peer, keeper, said)
    }

    fn with(change: impl FnOnce(&mut Settings)) -> Settings {
        let mut settings = Settings::default();
        change(&mut settings);
        settings
    }

    fn answer(settings: Settings) -> Reply {
        Reply::Settings { settings, status: ServiceStatus::default() }
    }

    fn at(keeper: &Keeper, parts: &[&str]) -> Value {
        value_at(&keeper.shown().unwrap(), &path(parts)).cloned().unwrap_or_default()
    }

    #[test]
    fn a_change_carries_only_its_own_key() {
        on_a_loop(async {
            let (peer, keeper, _) = followed().await;
            keeper.change(path(&["playback", "continue_next"]), json!(false));
            let (id, request) = peer.asked().await;
            let Request::SetSettings { changes } = request else { panic!("{request:?}") };
            assert_eq!(changes, json!({ "playback": { "continue_next": false } }));
            peer.answer(id, answer(with(|s| s.playback.continue_next = false)));
            // The id of an account may be anything.
            keeper.change(path(&["accounts", "connect", "matrix.1"]), json!(false));
            let (_, request) = peer.asked().await;
            let Request::SetSettings { changes } = request else { panic!("{request:?}") };
            assert_eq!(changes, json!({ "accounts": { "connect": { "matrix.1": false } } }));
        });
    }

    #[test]
    fn setting_a_control_from_an_event_sends_nothing() {
        on_a_loop(async {
            let (peer, keeper, _) = followed().await;
            peer.tell(Event::Settings { settings: with(|s| s.storage.videos_days = 30), status: ServiceStatus::default() });
            while at(&keeper, &["storage", "videos_days"]) != json!(30) {
                glib::timeout_future(std::time::Duration::from_millis(10)).await;
            }
            // What a control says when it is set to what is in force, also
            // that of an account nobody touched.
            keeper.change(path(&["storage", "videos_days"]), json!(30));
            keeper.change(path(&["storage", "images_days"]), json!(0));
            keeper.change(path(&["notifications", "accounts", "matrix-1"]), json!(true));
            assert!(peer.hears_nothing().await);
        });
    }

    #[test]
    fn a_change_that_cannot_be_goes_back_and_says_why() {
        on_a_loop(async {
            let (peer, keeper, said) = followed().await;
            keeper.change(path(&["privacy", "typing"]), json!(false));
            assert_eq!(at(&keeper, &["privacy", "typing"]), json!(false), "it shows what was chosen meanwhile");
            let (id, _) = peer.asked().await;
            peer.answer(id, Reply::Error { message: "no room".into() });
            while said.borrow().is_empty() {
                glib::timeout_future(std::time::Duration::from_millis(10)).await;
            }
            assert_eq!(at(&keeper, &["privacy", "typing"]), json!(true));
            assert_eq!(*said.borrow(), [tr("Could not save the settings")]);
        });
    }

    #[test]
    fn changes_go_one_after_the_other() {
        on_a_loop(async {
            let (peer, keeper, _) = followed().await;
            let enabled = path(&["notifications", "enabled"]);
            keeper.change(enabled.clone(), json!(false));
            keeper.change(path(&["notifications", "sound"]), json!(false));
            // On again before the service answered.
            keeper.change(enabled.clone(), json!(true));
            let (id, _) = peer.asked().await;
            assert!(peer.hears_nothing().await, "the second one waits for the first");
            peer.answer(id, answer(with(|s| s.notifications.enabled = false)));
            let (id, request) = peer.asked().await;
            let Request::SetSettings { changes } = request else { panic!("{request:?}") };
            assert_eq!(changes, json!({ "notifications": { "sound": false } }));
            // The answer to the first one is no reason to show it off.
            assert_eq!(at(&keeper, &["notifications", "enabled"]), json!(true));
            peer.answer(id, answer(with(|s| (s.notifications.enabled, s.notifications.sound) = (false, false))));
            let (id, request) = peer.asked().await;
            let Request::SetSettings { changes } = request else { panic!("{request:?}") };
            assert_eq!(changes, json!({ "notifications": { "enabled": true } }));
            peer.answer(id, answer(with(|s| s.notifications.sound = false)));
            assert!(peer.hears_nothing().await);
            assert_eq!(at(&keeper, &["notifications"])["enabled"], json!(true));
            assert_eq!(at(&keeper, &["notifications"])["sound"], json!(false));
        });
    }

    #[test]
    fn a_control_that_goes_back_and_forth_ends_where_it_was_left() {
        let mut choices = Choices { in_force: json!({ "a": true }), ..Choices::default() };
        let to = |value: bool| Change { path: path(&["a"]), value: json!(value) };
        assert!(!choices.want(to(true)));
        assert!(choices.want(to(false)));
        assert_eq!(choices.next(), Some(to(false)));
        assert!(choices.want(to(true)));
        assert!(choices.next().is_none());
        choices.answered(Some(json!({ "a": false })));
        assert_eq!(choices.shown(), json!({ "a": true }));
        assert_eq!(choices.next(), Some(to(true)));
        choices.answered(None);
        assert_eq!(choices.shown(), json!({ "a": false }), "it was refused");
    }

    #[test]
    fn whoever_shows_the_settings_hears_of_every_change() {
        on_a_loop(async {
            let (client, peer) = Peer::meet(&[feature::SETTINGS]).await;
            let told = Rc::new(Cell::new(0));
            let count = told.clone();
            let keeper = Keeper::new(client, Rc::new(|_| {}), move || count.set(count.get() + 1));
            assert!(keeper.shown().is_none(), "nothing is known yet");
            // Nothing to compare with: a control cannot have been moved.
            keeper.change(path(&["privacy", "typing"]), json!(false));
            keeper.ask();
            let (id, request) = peer.asked().await;
            assert!(matches!(request, Request::GetSettings), "{request:?}");
            peer.answer(id, answer(Settings::default()));
            while keeper.shown().is_none() {
                glib::timeout_future(std::time::Duration::from_millis(10)).await;
            }
            assert_eq!(told.get(), 1);
            keeper.change(path(&["privacy", "typing"]), json!(false));
            assert_eq!(told.get(), 2);
        });
    }
}
