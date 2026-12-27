//! The "add account" dialog: pick a protocol, then follow its linking steps.

mod number;
mod routes;
mod parts;
mod steps;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::{Account, LoginStart, LoginStep, Protocol};

use crate::client::Client;
use crate::explain::alone;
use crate::i18n::{tr, tr_dyn, trf};
use crate::{fit, motion, network};
use crate::toasts::{self, Toast};
use parts::{choice, column, group, head, hint, page, pill, wrapped};
use steps::{Field, Route};

/// Where the window forwards `Event::Login` while a dialog is open.
pub type LoginListener = Rc<dyn Fn(u64, &LoginStep)>;

/// How long the page that says that it went well stays.
const LINKED: Duration = Duration::from_millis(1200);
/// And the button that says that the code was copied.
const COPIED: Duration = Duration::from_secs(2);
/// A row that has others under it closes in this time.
const CLOSING: Duration = Duration::from_millis(300);

/// The way of WhatsApp for Android, that asks for the number on a page of its
/// own.
const ANDROID: &str = "whatsapp-android";

/// Where the dialog begins.
pub enum At<'a> {
    /// With the networks there are.
    Networks,
    /// On the page of one: "whatsapp", "telegram", "beeper" or "matrix".
    Network(&'static str),
    /// Where this account is linked again.
    Again(&'a Account),
}

struct Flow {
    /// `None` until the daemon answers the login request.
    id: Option<u64>,
    /// Steps that arrived before the id was known.
    early: Vec<(u64, LoginStep)>,
    /// Which start of a flow this is. The daemon's answer to a start names
    /// no start, so each one remembers its own number.
    attempt: u64,
}

/// Gives the flow under way the id the daemon answered start `attempt`
/// with, and returns the steps that were waiting for it. `None` when that
/// start is over (the page was left, or another flow was started since):
/// the answer is then of a flow nobody follows, to be cancelled.
fn adopt(current: &mut Option<Flow>, attempt: u64, id: u64) -> Option<Vec<(u64, LoginStep)>> {
    let flow = current.as_mut().filter(|f| f.attempt == attempt)?;
    flow.id = Some(id);
    Some(std::mem::take(&mut flow.early))
}

/// How an account is found by its id. The service tells of a new one before it
/// says that it is linked.
type Known = Box<dyn Fn(&str) -> Option<Account>>;

struct Dialog {
    dialog: adw::Dialog,
    nav: adw::NavigationView,
    progress: gtk::Box,
    client: Client,
    flow: RefCell<Option<Flow>>,
    /// Flows started so far.
    attempts: Cell<u64>,
    /// How the flow under way was started, for one more try. It may hold a
    /// password: it goes with the page of the flow.
    last: RefCell<Option<LoginStart>>,
    /// Shows a text in the dialog.
    toast: Toast,
    /// The code being asked for goes to the WhatsApp of the Android container.
    android: Cell<bool>,
    arton: Cell<bool>,
    pairing: RefCell<Option<adw::Dialog>>,
    /// The way of the flow under way, and the step of it the user is at.
    route: Cell<Option<Route>>,
    at: Cell<Option<usize>>,
    known: Known,
    /// The account that was linked.
    linked: RefCell<Option<String>>,
    me: Weak<Dialog>,
}

/// The helper that reaches WhatsApp inside Waydroid or Andromeda, when this
/// system has one of them.
fn android_helper() -> Option<PathBuf> {
    let has_container = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| dir.join("andromeda").exists() || dir.join("waydroid").exists())
    });
    if !has_container {
        return None;
    }
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("confluence-android-link")));
    [beside, Some(PathBuf::from("/usr/libexec/confluence/confluence-android-link"))]
        .into_iter()
        .flatten()
        .find(|p| p.exists())
}

/// Whether ARTON, which runs the WhatsApp of Android on this system, is where
/// the service looks for it.
fn arton_here() -> bool {
    if std::env::var_os("CONFLUENCE_DEMO_ARTON").is_some() {
        return true;
    }
    if let Some(file) = std::env::var_os("CONFLUENCE_ARTON") {
        return PathBuf::from(file).is_file();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let local = home.iter().flat_map(|home| [".local/bin/arton", ".local/opt/arton/arton/arton"].map(|file| home.join(file)));
    local.chain([PathBuf::from("/usr/bin/arton")]).any(|file| file.is_file())
}

/// Runs the helper and reports whether it succeeded.
async fn run_helper(args: &[&str], as_root: bool) -> bool {
    let Some(helper) = android_helper() else { return false };
    let helper = helper.to_string_lossy().into_owned();
    let mut argv: Vec<&std::ffi::OsStr> = Vec::new();
    if as_root {
        argv.push("pkexec".as_ref());
    }
    argv.push(helper.as_ref());
    argv.extend(args.iter().map(|a| std::ffi::OsStr::new(*a)));
    match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_SILENCE) {
        Ok(process) => process.wait_check_future().await.is_ok(),
        Err(e) => {
            log::warn!("[login] cannot run the Android helper: {e}");
            false
        }
    }
}

impl Dialog {
    fn set_progress(&self, children: &[gtk::Widget]) {
        // Nothing that goes away here has the focus: it would be on its way to
        // the next one, that goes as well.
        if self.progress.focus_child().is_some() && let Some(root) = self.progress.root() {
            root.set_focus(gtk::Widget::NONE);
        }
        while let Some(child) = self.progress.first_child() {
            self.progress.remove(&child);
        }
        for child in children {
            self.progress.append(child);
        }
        motion::fade(&self.progress);
        self.keep_focus();
        self.fit_height();
    }

    /// Makes the dialog as high as the page on show. By itself it stays as high
    /// as its first one was.
    fn fit_height(&self) {
        let weak = self.me.clone();
        glib::idle_add_local_once(move || {
            let Some(this) = weak.upgrade() else { return };
            let width = Some(this.nav.width()).filter(|width| *width > 0);
            let page = this.nav.visible_page();
            if let Some(height) = page.zip(width).and_then(|(page, width)| parts::height(&page, width)) {
                this.dialog.set_content_height(height);
            }
        });
    }

    /// Has the keys go to the dialog. What had the focus may be gone, and then
    /// not even Escape would come here.
    fn keep_focus(&self) {
        let weak = self.me.clone();
        glib::idle_add_local_once(move || {
            let Some(this) = weak.upgrade() else { return };
            let Some(root) = this.dialog.root() else { return };
            if !root.focus().is_some_and(|focus| focus.is_ancestor(&this.dialog) && focus.is_mapped()) {
                this.nav.child_focus(gtk::DirectionType::TabForward);
            }
        });
    }

    /// The steps of the way that is gone, when there are any to show.
    fn steps(&self) -> Option<gtk::Widget> {
        let route = self.route.get()?;
        Some(parts::steps(route.steps(), self.at.get()).upcast())
    }

    fn working(&self, message: &str) {
        let busy = motion::busy(32);
        busy.set_halign(gtk::Align::Center);
        // On another device nothing is done yet, or all of it.
        let steps = self.steps().filter(|_| self.at.get().is_some());
        let waits = [busy, wrapped(message).upcast()];
        self.set_progress(&steps.into_iter().chain(waits).collect::<Vec<_>>());
    }

    /// Starts a flow and shows the progress page.
    fn begin(&self, start: LoginStart) {
        self.cancel();
        let route = Route::of(&start, self.android.get());
        self.route.set(route);
        self.at.set(route.and_then(|route| route.at(&LoginStep::Working { message: String::new() })));
        *self.last.borrow_mut() = Some(start.clone());
        let attempt = self.attempts.get() + 1;
        self.attempts.set(attempt);
        *self.flow.borrow_mut() = Some(Flow { id: None, early: Vec::new(), attempt });
        self.working(tr("Connecting…"));
        if self.nav.visible_page().and_then(|page| page.tag()).as_deref() != Some("progress") {
            self.nav.push_by_tag("progress");
        }
        let Some(this) = self.me.upgrade() else { return };
        glib::spawn_future_local(async move {
            match this.client.request(Request::Login { start }).await {
                Ok(Reply::Flow { flow }) => {
                    let early = adopt(&mut this.flow.borrow_mut(), attempt, flow);
                    let Some(early) = early else {
                        // The page was left before the daemon answered, and
                        // another flow may be under way by now.
                        this.client.send(Request::LoginCancel { flow });
                        return;
                    };
                    for (id, step) in early {
                        this.step(id, &step);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    // A start that is over has nothing to report.
                    let current = this.flow.borrow().as_ref().is_some_and(|f| f.attempt == attempt);
                    if current {
                        this.failed(&format!("{e:#}"));
                    }
                }
            }
        });
    }

    fn cancel(&self) {
        if let Some(view) = self.pairing.take() { view.close(); }
        if let Some(Flow { id: Some(flow), .. }) = self.flow.borrow_mut().take() {
            self.client.send(Request::LoginCancel { flow });
        }
    }

    /// The page of the flow was left.
    fn leave(&self) {
        self.cancel();
        self.last.take();
    }

    /// A button that does the same once more.
    fn once_more(&self) -> gtk::Button {
        let again = pill(tr("Try again"), true);
        let weak = self.me.clone();
        again.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let last = this.last.borrow().clone();
            if let Some(start) = last {
                this.begin(start);
            }
        });
        again
    }

    fn failed(&self, message: &str) {
        *self.flow.borrow_mut() = None;
        log::warn!("[login] an account was not linked: {message}");
        let status = adw::StatusPage::new();
        status.add_css_class("compact");
        status.set_icon_name(Some("dialog-warning-symbolic"));
        status.set_title(tr("Could not link the account"));
        // The description is read as markup, and this text is the network's.
        status.set_description(Some(&glib::markup_escape_text(&alone(&tr_dyn(message)))));
        let other = pill(tr("Use another method"), false);
        let weak = self.me.clone();
        other.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.nav.pop_to_tag(this.route.get().map_or("protocols", ways));
            }
        });
        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
        buttons.append(&self.once_more());
        buttons.append(&other);
        self.set_progress(&[status.upcast(), buttons.upcast()]);
    }

    /// Says who is there now, and closes.
    fn done(&self, account: &str) {
        *self.flow.borrow_mut() = None;
        self.last.take();
        *self.linked.borrow_mut() = Some(account.to_string());
        let account = (self.known)(account);
        let (name, address) = match &account {
            Some(account) => {
                let own = account.display_name.clone().filter(|name| !name.trim().is_empty());
                (own.unwrap_or_else(|| account.label.clone()), account.label.clone())
            }
            None => (tr("Linked").to_string(), String::new()),
        };
        let mark = gtk::Image::from_icon_name("object-select-symbolic");
        mark.add_css_class("linked-mark");
        mark.set_halign(gtk::Align::End);
        mark.set_valign(gtk::Align::End);
        let face = gtk::Overlay::new();
        face.set_halign(gtk::Align::Center);
        face.set_child(Some(&adw::Avatar::new(72, Some(&name), account.is_some())));
        face.add_overlay(&mark);
        let title = wrapped(&name);
        title.add_css_class("title-2");
        let words = gtk::Box::new(gtk::Orientation::Vertical, 6);
        words.append(&title);
        if address != name && !address.is_empty() {
            words.append(&hint(&address));
        }
        self.set_progress(&[face.clone().upcast(), words.upcast(), wrapped(tr("Bringing your chats…")).upcast()]);
        motion::pop(&mark);
        let weak = self.me.clone();
        glib::timeout_add_local_once(LINKED, move || {
            if let Some(this) = weak.upgrade() {
                this.dialog.close();
            }
        });
    }

    fn step(&self, flow: u64, step: &LoginStep) {
        {
            let mut current = self.flow.borrow_mut();
            let Some(f) = current.as_mut() else { return };
            match f.id {
                None => {
                    f.early.push((flow, step.clone()));
                    return;
                }
                Some(id) if id != flow => return,
                Some(_) => {}
            }
        }
        if let Some(view) = self.pairing.take() { view.close(); }
        if !matches!(step, LoginStep::Working { .. }) {
            self.at.set(self.route.get().and_then(|route| route.at(step)));
        }
        match step {
            LoginStep::Working { message } => self.working(&tr_dyn(message)),
            LoginStep::OpenUrl { url } => self.lead_to(url),
            LoginStep::NeedInput { prompt } => self.ask(flow, prompt),
            LoginStep::ShowQr { data } => {
                let how = if self.route.get() == Some(Route::TelegramQr) {
                    tr("In Telegram on your phone open Settings, Devices, Link desktop device and scan this code.")
                } else {
                    tr("In WhatsApp open Linked devices, choose Link a device and scan this code.")
                };
                let card = parts::qr_card(data, self.nav.width(), how);
                self.set_progress(&[card].into_iter().chain(self.steps()).collect::<Vec<_>>());
            }
            LoginStep::ShowPairCode { code, valid_ms } => self.show_code(code, *valid_ms),
            LoginStep::Done { account } => self.done(account),
            LoginStep::Failed { message } => self.failed(message),
        }
    }

    /// Has the user go on in the browser.
    fn lead_to(&self, url: &str) {
        let address = gtk::Label::new(Some(url));
        address.set_wrap(true);
        address.set_wrap_mode(gtk::pango::WrapMode::Char);
        address.set_selectable(true);
        address.add_css_class("caption");
        let open = pill(tr("Open in browser"), true);
        let (target, toast) = (url.to_string(), self.toast.clone());
        let launch = move |widget: &gtk::Widget| {
            let window = widget.root().and_downcast::<gtk::Window>();
            let toast = toast.clone();
            gtk::UriLauncher::new(&target).launch(window.as_ref(), gio::Cancellable::NONE, move |opened| {
                if let Err(e) = opened {
                    log::warn!("[login] opening the page of the server: {e}");
                    toast(tr("Could not open the link").to_string());
                }
            });
        };
        launch(self.progress.upcast_ref());
        open.connect_clicked(move |b| launch(b.upcast_ref()));
        let page = [wrapped(tr("Open this address to continue:")).upcast(), address.upcast(), open.clone().upcast()];
        self.set_progress(&self.steps().into_iter().chain(page).collect::<Vec<_>>());
        // Or else the address has it, and is marked whole.
        open.grab_focus();
        // What comes next, comes after that.
        self.at.set(self.at.get().map(|at| at + 1));
    }

    /// Asks for what the network wants to know.
    fn ask(&self, flow: u64, prompt: &str) {
        let field = steps::field(prompt);
        // A password is typed hidden.
        let entry: adw::EntryRow = match field {
            Field::Password => adw::PasswordEntryRow::new().upcast(),
            _ => adw::EntryRow::new(),
        };
        entry.set_title(match field {
            Field::Password => tr("Password"),
            Field::Code { .. } => tr("Code"),
            Field::Words => tr("Your answer"),
        });
        if matches!(field, Field::Code { .. }) {
            entry.set_input_purpose(gtk::InputPurpose::Digits);
            entry.add_css_class("numeric");
        }
        let send = pill(tr("Continue"), true);
        send.set_sensitive(false);
        let (weak, of) = (self.me.clone(), entry.downgrade());
        let sent = Rc::new(Cell::new(false));
        let submit = move || {
            let (Some(this), Some(entry)) = (weak.upgrade(), of.upgrade()) else { return };
            let Some(text) = steps::answer(field, &entry.text()).filter(|_| !sent.get()) else { return };
            sent.set(true);
            this.working(tr("Connecting…"));
            this.client.send(Request::LoginInput { flow, text });
        };
        let on_enter = submit.clone();
        entry.connect_entry_activated(move |_| on_enter());
        let (button, whole) = (send.downgrade(), submit.clone());
        entry.connect_changed(move |entry| {
            let text = entry.text();
            if let Some(button) = button.upgrade() {
                button.set_sensitive(steps::answer(field, &text).is_some());
            }
            if steps::goes_by_itself(field, &text) {
                // The field goes with that, and is still in the middle of this.
                glib::idle_add_local_once(whole.clone());
            }
        });
        send.connect_clicked(move |_| submit());
        let page = [wrapped(&tr_dyn(prompt)).upcast(), group(&[&entry]).upcast(), send.upcast()];
        self.set_progress(&self.steps().into_iter().chain(page).collect::<Vec<_>>());
        entry.grab_focus();
    }

    /// Shows a code to be typed in WhatsApp, and how long it can be.
    fn show_code(&self, code: &str, valid_ms: Option<u64>) {
        let android = self.route.get() == Some(Route::WhatsappAndroid);
        let boxes = parts::code_boxes(
            code,
            if android {
                tr("WhatsApp for Android runs on this device: open it and paste the code, or let Confluence type it.")
            } else {
                tr("In WhatsApp open Linked devices, choose Link a device, then Link with phone number, and type this code.")
            },
        );
        let copy = pill(tr("Copy code"), false);
        let dashed = parts::dashed(code);
        // The button says so itself: a toast would lie over it.
        let copied = move |copy: &gtk::Button| {
            copy.clipboard().set_text(&dashed);
            copy.set_label(tr("Code copied"));
            let copy = copy.downgrade();
            glib::timeout_add_local_once(COPIED, move || {
                if let Some(copy) = copy.upgrade() {
                    copy.set_label(tr("Copy code"));
                }
            });
        };
        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
        if android {
            // The phone app is on this very screen: no camera can read a code
            // here, so it is pasted or typed for the user.
            copied(&copy);
            let open = pill(tr("Open WhatsApp for Android"), true);
            open.connect_clicked(|_| {
                glib::spawn_future_local(async {
                    run_helper(&["launch"], false).await;
                });
            });
            let type_it = pill(tr("Type it for me"), false);
            let (toast, code) = (self.toast.clone(), code.to_string());
            type_it.connect_clicked(move |b| {
                b.set_sensitive(false);
                let (toast, code, b) = (toast.clone(), code.clone(), b.clone());
                glib::spawn_future_local(async move {
                    if !run_helper(&["type", &code], true).await {
                        toast(tr("Could not type the code; enter it by hand.").to_string());
                    }
                    b.set_sensitive(true);
                });
            });
            buttons.append(&open);
            buttons.append(&type_it);
        }
        if self.arton.get() {
            let open = pill(tr("Open WhatsApp in ARTON"), true);
            let (weak, code) = (self.me.clone(), code.to_string());
            open.connect_clicked(move |button| {
                if let Some(this) = weak.upgrade() {
                    let view = crate::official::pair(button, code.clone());
                    this.pairing.replace(Some(view));
                }
            });
            buttons.append(&open);
        }
        copy.connect_clicked(move |copy| copied(copy));
        buttons.append(&copy);
        let mut widgets: Vec<gtk::Widget> = self.steps().into_iter().collect();
        let place = gtk::Box::new(gtk::Orientation::Vertical, 12);
        place.append(&boxes);
        if let Some(valid) = valid_ms {
            place.append(&self.count_down(valid, &boxes, &buttons));
        }
        widgets.push(place.upcast());
        widgets.push(buttons.upcast());
        self.set_progress(&widgets);
    }

    /// Says how long a code can still be typed, and when it no longer can. The
    /// network sends another one by itself, if it does.
    fn count_down(&self, valid_ms: u64, boxes: &gtk::Box, buttons: &gtk::Box) -> gtk::Label {
        // By the clock on the wall: that one goes on while the device sleeps.
        let now = || glib::real_time() / 1000;
        let end = now().saturating_add(i64::try_from(valid_ms).unwrap_or(i64::MAX));
        let label = hint("");
        label.add_css_class("numeric");
        let (weak, boxes, buttons) = (self.me.clone(), boxes.downgrade(), buttons.downgrade());
        let show = move |label: &gtk::Label| match steps::countdown(steps::left(end, now())) {
            Some(left) => {
                label.set_text(&trf("Code valid for {}", &left));
                true
            }
            None => {
                label.set_text(tr("The code has expired"));
                let (Some(this), Some(boxes), Some(buttons)) = (weak.upgrade(), boxes.upgrade(), buttons.upgrade()) else {
                    return false;
                };
                if let Some(view) = this.pairing.take() { view.close(); }
                boxes.add_css_class("expired");
                while let Some(button) = buttons.first_child() {
                    buttons.remove(&button);
                }
                buttons.append(&this.once_more());
                this.keep_focus();
                false
            }
        };
        if show(&label) {
            let label = label.downgrade();
            glib::timeout_add_local(Duration::from_millis(500), move || {
                // It is over with the page as well.
                let there = label.upgrade().filter(|label| label.root().is_some());
                if there.is_some_and(|label| show(&label)) { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }
        label
    }

    /// The field for a phone number, what one looks like, and the button that
    /// goes on with it once it is long enough. `go` gets its digits.
    fn number(&self, suggested: bool, go: impl Fn(&Dialog, String) + 'static) -> gtk::Box {
        let phone = adw::EntryRow::new();
        phone.set_title(tr("Phone number with country code"));
        phone.set_input_purpose(gtk::InputPurpose::Phone);
        let prefix = gtk::Label::new(Some(&number::prefix("")));
        prefix.add_css_class("number-prefix");
        phone.add_prefix(&prefix);
        let get_code = pill(tr("Get code"), suggested);
        get_code.set_sensitive(false);
        let example = hint(tr("Example: +34 612 345 678"));
        example.add_css_class("caption");
        let (weak, field) = (self.me.clone(), phone.downgrade());
        let submit = move || {
            let (Some(this), Some(field)) = (weak.upgrade(), field.upgrade()) else { return };
            if number::is_enough(&field.text()) {
                go(&this, number::digits(&field.text()));
            }
        };
        let button = get_code.clone();
        phone.connect_changed(move |phone| {
            prefix.set_text(&number::prefix(&phone.text()));
            button.set_sensitive(number::is_enough(&phone.text()));
        });
        let submit = Rc::new(submit);
        let on_enter = submit.clone();
        phone.connect_entry_activated(move |_| on_enter());
        get_code.connect_clicked(move |_| submit());
        let field = gtk::Box::new(gtk::Orientation::Vertical, 6);
        field.append(&group(&[&phone]));
        field.append(&example);
        let all = gtk::Box::new(gtk::Orientation::Vertical, 12);
        all.append(&field);
        all.append(&get_code);
        all
    }

    /// Has the dialog go back to its height when a row with others under it is
    /// closed. That there is less on a page shows in nothing else.
    fn follow(&self, row: &adw::ExpanderRow) {
        let weak = self.me.clone();
        row.connect_expanded_notify(move |row| {
            let weak = weak.clone();
            let closed = move || {
                if let Some(this) = weak.upgrade() {
                    this.fit_height();
                }
            };
            if !row.is_expanded() {
                glib::timeout_add_local_once(CLOSING, closed);
            }
        });
    }

    /// The two ways that WhatsApp and Telegram have. On a phone the number comes
    /// first: it cannot take a picture of its own screen.
    fn two_ways(&self, body: &gtk::Box, by_qr: &str, qr: impl Fn(&Dialog) + 'static, go: impl Fn(&Dialog, String) + 'static) {
        let wide = fit::is_wide();
        let scan = pill(by_qr, wide);
        let weak = self.me.clone();
        scan.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                qr(&this);
            }
        });
        let number = self.number(!wide, go);
        let or = |text: &'static str| {
            let or = hint(tr(text));
            or.set_margin_top(6);
            or
        };
        if wide {
            body.append(&scan);
            body.append(&or("Or with your phone number:"));
            body.append(&number);
        } else {
            body.append(&number);
            body.append(&or("Do you have another device?"));
            body.append(&scan);
        }
    }

    /// The networks there are.
    fn networks(&self) -> adw::NavigationPage {
        let protocols = adw::PreferencesGroup::new();
        for (tag, title, subtitle) in [
            ("whatsapp", tr("WhatsApp"), tr("Choose a WhatsApp connection")),
            ("telegram", tr("Telegram"), tr("Direct, with your phone number or a QR code")),
            ("beeper", tr("Beeper"), tr("Matrix with Beeper's bridges")),
            ("matrix", tr("Matrix"), tr("Any Matrix homeserver")),
        ] {
            let row = choice(tag, title, subtitle);
            let weak = self.me.clone();
            row.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.nav.push_by_tag(tag);
                }
            });
            protocols.add(&row);
        }
        if std::env::var_os("CONFLUENCE_DEMO").is_some() {
            let demo = choice("demo", tr("Demo"), tr("Offline sample account"));
            let weak = self.me.clone();
            demo.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.begin(LoginStart::Demo);
                }
            });
            protocols.add(&demo);
        }
        page(tr("What do you want to add?"), "protocols", &protocols)
    }

    /// Matrix: with the browser, or with a password.
    fn matrix(&self) -> adw::NavigationPage {
        let homeserver = adw::EntryRow::new();
        homeserver.set_title(tr("Homeserver"));
        homeserver.set_text("matrix.org");
        homeserver.set_input_purpose(gtk::InputPurpose::Url);
        // Most have theirs there, and need not see that there are others.
        let server = adw::ExpanderRow::new();
        server.set_title(tr("Homeserver"));
        server.set_use_markup(false);
        server.add_row(&homeserver);
        self.follow(&server);
        let user = adw::EntryRow::new();
        user.set_title(tr("User"));
        let password = adw::PasswordEntryRow::new();
        password.set_title(tr("Password"));
        let sso = pill(tr("Sign in with the browser"), true);
        let sign_in = pill(tr("Sign in"), false);
        let ready = {
            let (homeserver, server, user, password) = (homeserver.clone(), server.clone(), user.clone(), password.clone());
            let (sso, sign_in) = (sso.clone(), sign_in.clone());
            move || {
                let address = homeserver.text();
                server.set_subtitle(address.trim());
                sso.set_sensitive(!address.trim().is_empty());
                sign_in.set_sensitive(![address.trim(), user.text().trim(), &password.text()].contains(&""));
            }
        };
        ready();
        for field in [homeserver.upcast_ref::<gtk::Editable>(), user.upcast_ref(), password.upcast_ref()] {
            let ready = ready.clone();
            field.connect_changed(move |_| ready());
        }
        let (weak, address) = (self.me.clone(), homeserver.clone());
        sso.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.begin(LoginStart::MatrixSso { homeserver: address.text().trim().to_string() });
            }
        });
        let submit = {
            let (weak, user, password) = (self.me.clone(), user.clone(), password.clone());
            move || {
                let Some(this) = weak.upgrade() else { return };
                let (server, name) = (homeserver.text().trim().to_string(), user.text().trim().to_string());
                if server.is_empty() || name.is_empty() || password.text().is_empty() {
                    return;
                }
                this.begin(LoginStart::MatrixPassword { homeserver: server, user: name, password: password.text().to_string() });
                // Not kept on screen longer than needed.
                password.set_text("");
            }
        };
        let on_enter = submit.clone();
        password.connect_entry_activated(move |_| on_enter());
        sign_in.connect_clicked(move |_| submit());
        let body = column();
        body.append(&head("matrix", tr("Matrix"), tr("Any Matrix homeserver")));
        body.append(&group(&[&server]));
        body.append(&sso);
        body.append(&group(&[&user, &password]));
        body.append(&sign_in);
        page(tr("Matrix"), "matrix", &body)
    }

    /// Beeper: e-mail, then the code it sends.
    fn beeper(&self) -> adw::NavigationPage {
        let email = adw::EntryRow::new();
        email.set_title(tr("E-mail"));
        email.set_input_purpose(gtk::InputPurpose::Email);
        let send_code = pill(tr("Send code"), true);
        send_code.set_sensitive(false);
        let (weak, field) = (self.me.clone(), email.downgrade());
        let submit = move || {
            let (Some(this), Some(field)) = (weak.upgrade(), field.upgrade()) else { return };
            let address = field.text().trim().to_string();
            if address.contains('@') {
                this.begin(LoginStart::Beeper { email: address });
            }
        };
        let button = send_code.clone();
        email.connect_changed(move |email| button.set_sensitive(email.text().contains('@')));
        let on_enter = submit.clone();
        email.connect_entry_activated(move |_| on_enter());
        send_code.connect_clicked(move |_| submit());
        let body = column();
        body.append(&head("beeper", tr("Beeper"), tr("Matrix with Beeper's bridges")));
        body.append(&group(&[&email]));
        body.append(&send_code);
        page(tr("Beeper"), "beeper", &body)
    }

    /// WhatsApp Web: Confluence as a linked device. Where the WhatsApp of the
    /// phone is on this very device there are two ways that need no second
    /// screen, each under its own name and only where its Android is; the ways
    /// for another phone come after them.
    fn whatsapp(&self) -> adw::NavigationPage {
        let body = column();
        body.append(&head("whatsapp", tr("WhatsApp Web"), tr("Confluence as a linked device of the WhatsApp on your phone.")));
        let here = group(&[]);
        here.set_title(tr("With the WhatsApp on this device"));
        let ways = [
            (arton_here(), "whatsapp-arton", tr("Take the session from WhatsApp in ARTON"), tr("Opens the app in a view of its own and types the code there.")),
            (android_helper().is_some(), ANDROID, tr("Sync with WhatsApp in Andromeda"), tr("Only to link: types the code into the app in Andromeda or Waydroid.")),
        ];
        let mut any = false;
        for (_, tag, title, help) in ways.into_iter().filter(|way| way.0) {
            let way = choice("whatsapp", title, help);
            let weak = self.me.clone();
            way.connect_activated(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.nav.push_by_tag(tag);
                }
            });
            here.add(&way);
            any = true;
        }
        if any {
            body.append(&here);
            let elsewhere = hint(tr("With another phone"));
            elsewhere.add_css_class("heading");
            body.append(&elsewhere);
        }
        let qr = |this: &Dialog| {
            this.android.set(false);
            this.arton.set(false);
            this.begin(LoginStart::WhatsappQr);
        };
        self.two_ways(&body, tr("Link with a QR code"), qr, |this, phone| {
            this.android.set(false);
            this.arton.set(false);
            this.begin(LoginStart::WhatsappCode { phone });
        });
        page(tr("WhatsApp"), "whatsapp-web", &body)
    }

    fn whatsapp_arton(&self) -> adw::NavigationPage {
        let body = column();
        body.append(&head("whatsapp", tr("Take the session from WhatsApp in ARTON"), tr("Opens the app in a view of its own and types the code there.")));
        body.append(&self.number(true, |this, phone| {
            this.android.set(false);
            this.arton.set(true);
            this.begin(LoginStart::WhatsappCode { phone });
        }));
        page(tr("WhatsApp"), "whatsapp-arton", &body)
    }

    fn whatsapp_android(&self) -> adw::NavigationPage {
        let body = column();
        body.append(&head("whatsapp", tr("Sync with WhatsApp in Andromeda"), tr("Only to link: types the code into the app in Andromeda or Waydroid.")));
        body.append(&self.number(true, |this, phone| {
            this.android.set(true);
            this.arton.set(false);
            this.begin(LoginStart::WhatsappCode { phone });
        }));
        page(tr("WhatsApp"), ANDROID, &body)
    }

    /// Telegram: phone number or QR code, and the credentials Telegram asks
    /// every program for.
    fn telegram(&self) -> adw::NavigationPage {
        let api_id = adw::EntryRow::new();
        api_id.set_title(tr("API ID"));
        api_id.set_input_purpose(gtk::InputPurpose::Digits);
        let api_hash = adw::EntryRow::new();
        api_hash.set_title(tr("API hash"));
        let credentials = adw::ExpanderRow::new();
        credentials.set_title(tr("API credentials"));
        // They are asked for once: the service remembers the pair that worked.
        credentials.set_subtitle(tr("Needed the first time"));
        credentials.set_expanded(true);
        credentials.add_row(&api_id);
        credentials.add_row(&api_hash);
        self.follow(&credentials);
        let where_from = hint(tr(
            "Telegram asks every program for its own credentials. Get yours at my.telegram.org, under API development tools.",
        ));
        where_from.add_css_class("caption");
        let own = gtk::Box::new(gtk::Orientation::Vertical, 12);
        own.append(&group(&[&credentials]));
        own.append(&where_from);
        own.set_visible(false);
        {
            // The credentials are asked for only while the service has none:
            // built into the program or remembered, they stay out of sight.
            let (client, own) = (self.client.clone(), own.clone());
            glib::spawn_future_local(async move {
                let has = matches!(client.request(Request::TelegramApi).await, Ok(Reply::Flag { value: true }));
                own.set_visible(!has);
            });
        }
        // The pair typed, or nothing for the service to use the one it has.
        let typed = move || {
            let id = api_id.text().trim().parse::<i32>().ok();
            let hash = Some(api_hash.text().trim().to_string()).filter(|h| !h.is_empty());
            (id, hash)
        };
        let body = column();
        body.append(&head("telegram", tr("Telegram"), tr("Direct, with your phone number or a QR code")));
        body.append(&own);
        let pair = typed.clone();
        let qr = move |this: &Dialog| {
            let (api_id, api_hash) = pair();
            this.begin(LoginStart::TelegramQr { api_id, api_hash });
        };
        self.two_ways(&body, tr("Sign in with a QR code"), qr, move |this, digits| {
            let (api_id, api_hash) = typed();
            this.begin(LoginStart::Telegram { phone: format!("+{digits}"), api_id, api_hash });
        });
        page(tr("Telegram"), "telegram", &body)
    }
}

/// The page with the ways there are for the network of a route.
fn ways(route: Route) -> &'static str {
    match route {
        Route::WhatsappQr | Route::WhatsappNumber | Route::WhatsappAndroid => "whatsapp",
        Route::TelegramQr | Route::TelegramNumber => "telegram",
        Route::Beeper => "beeper",
        Route::MatrixBrowser | Route::MatrixPassword => "matrix",
    }
}

/// The page of the network of an account that is linked again. The demo has
/// none.
fn page_of(account: &Account) -> Option<&'static str> {
    match account.protocol {
        Protocol::Matrix if network::is_beeper(account) => Some("beeper"),
        Protocol::Matrix => Some("matrix"),
        Protocol::Whatsapp => Some("whatsapp"),
        Protocol::Telegram => Some("telegram"),
        Protocol::Demo => None,
    }
}

/// Opens the dialog and returns the listener the window must feed with login
/// events until the dialog closes. `on_closed` tells when, and which account was
/// linked if one was. `known` finds an account by its id.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    client: Client,
    at: At,
    behind: Toast,
    known: impl Fn(&str) -> Option<Account> + 'static,
    on_closed: impl Fn(Option<String>) + 'static,
) -> LoginListener {
    let dialog = adw::Dialog::new();
    dialog.set_title(tr("Add account"));
    // As high as the page that is shown.
    dialog.set_content_width(440);
    let nav = adw::NavigationView::new();
    let overlay = adw::ToastOverlay::new();
    overlay.set_child(Some(&nav));
    dialog.set_child(Some(&overlay));
    let toast = toasts::over(&overlay, toasts::USUAL, behind);
    let progress = column();
    progress.set_valign(gtk::Align::Center);
    let this = Rc::new_cyclic(|me: &Weak<Dialog>| Dialog {
        dialog,
        nav,
        progress,
        client,
        flow: RefCell::new(None),
        attempts: Cell::new(0),
        last: RefCell::new(None),
        toast,
        android: Cell::new(false),
        arton: Cell::new(false),
        pairing: RefCell::new(None),
        route: Cell::new(None),
        at: Cell::new(None),
        known: Box::new(known),
        linked: RefCell::new(None),
        me: me.clone(),
    });

    let progress_page = page(tr("Add account"), "progress", &this.progress);
    let networks = [this.matrix(), this.beeper(), this.routes(), this.whatsapp(), this.whatsapp_arton(), this.whatsapp_android(), this.telegram()];
    for page in [this.networks()].iter().chain(&networks).chain([&progress_page]) {
        this.nav.add(page);
        let weak = this.me.clone();
        parts::when_grown(page, move || {
            if let Some(this) = weak.upgrade() {
                this.fit_height();
            }
        });
    }
    let weak = this.me.clone();
    this.nav.connect_visible_page_notify(move |_| {
        if let Some(this) = weak.upgrade() {
            this.fit_height();
        }
    });
    // Going back from the progress page abandons the flow.
    let weak = this.me.clone();
    progress_page.connect_hidden(move |_| {
        if let Some(this) = weak.upgrade() {
            this.leave();
        }
    });

    let weak = this.me.clone();
    this.dialog.connect_closed(move |_| {
        if let Some(this) = weak.upgrade() {
            this.leave();
            on_closed(this.linked.take());
        }
    });
    let start = match at {
        At::Networks => None,
        At::Network(tag) => Some(tag),
        At::Again(account) => page_of(account),
    };
    if let Some(tag) = start {
        this.nav.replace_with_tags(&["protocols", tag]);
    }
    this.dialog.present(Some(parent));

    Rc::new(move |flow, step| this.step(flow, step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_goes_to_the_start_it_belongs_to() {
        let step = LoginStep::Working { message: "Connecting".into() };
        // The first flow was left before the daemon answered and a second
        // one was started, which already has a step waiting.
        let mut current = Some(Flow { id: None, early: vec![(11, step.clone())], attempt: 2 });
        assert!(adopt(&mut current, 1, 10).is_none(), "the answer to the first start is nobody's");
        assert_eq!(current.as_ref().unwrap().id, None);
        assert_eq!(current.as_ref().unwrap().early.len(), 1);

        let early = adopt(&mut current, 2, 11).expect("the second start gets its own answer");
        assert_eq!(early, [(11, step)]);
        assert_eq!(current.as_ref().unwrap().id, Some(11));

        // The page was left and nothing was started since.
        assert!(adopt(&mut None, 2, 11).is_none());
    }

    #[test]
    fn an_account_is_linked_again_on_the_page_of_its_network() {
        let account = |protocol| crate::network::tests::account("a", protocol);
        assert_eq!(page_of(&account(Protocol::Matrix)), Some("matrix"));
        assert_eq!(page_of(&Account { label: "@a:beeper.com".into(), ..account(Protocol::Matrix) }), Some("beeper"));
        assert_eq!(page_of(&account(Protocol::Telegram)), Some("telegram"));
        assert_eq!(page_of(&account(Protocol::Demo)), None);
    }
}
