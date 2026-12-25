//! The "add account" dialog: pick a protocol, then follow its linking steps.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::{Account, LoginStart, LoginStep, Protocol};

use crate::client::Client;
use crate::i18n::{tr, tr_dyn};
use crate::{motion, network};
use crate::toasts::{self, Toast};

/// Where the window forwards `Event::Login` while a dialog is open.
pub type LoginListener = Rc<dyn Fn(u64, &LoginStep)>;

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

struct Dialog {
    dialog: adw::Dialog,
    nav: adw::NavigationView,
    progress: gtk::Box,
    client: Client,
    flow: RefCell<Option<Flow>>,
    /// Flows started so far.
    attempts: Cell<u64>,
    /// Shows a text in the dialog.
    toast: Toast,
    /// Shows one in the window behind it, for when the dialog closes.
    behind: Toast,
    /// The code being asked for goes to the WhatsApp of the Android container.
    android: Cell<bool>,
    /// The network of the flow under way: it decides how a QR code is
    /// explained.
    protocol: Cell<Protocol>,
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

fn page(title: &str, tag: &str, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    let clamp = adw::Clamp::new();
    clamp.set_maximum_size(420);
    clamp.set_margin_top(12);
    clamp.set_margin_bottom(12);
    clamp.set_margin_start(12);
    clamp.set_margin_end(12);
    clamp.set_child(Some(child));
    scroll.set_child(Some(&clamp));
    view.set_content(Some(&scroll));
    let page = adw::NavigationPage::new(&view, title);
    page.set_tag(Some(tag));
    page
}

fn choice(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row
}

fn pill(label: &str, suggested: bool) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("pill");
    if suggested {
        button.add_css_class("suggested-action");
    }
    button.set_halign(gtk::Align::Center);
    button
}

fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 18)
}

fn group(rows: &[&dyn AsRef<gtk::Widget>]) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    for row in rows {
        group.add(row.as_ref());
    }
    group
}

fn wrapped(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_justify(gtk::Justification::Center);
    label
}

/// Square drawing of a QR code, dark on white whatever the theme.
fn qr_widget(data: &str) -> gtk::Widget {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return wrapped(data).upcast();
    };
    let width = code.width();
    let cells = code.to_colors();
    let area = gtk::DrawingArea::new();
    area.set_content_width(260);
    area.set_content_height(260);
    area.set_halign(gtk::Align::Center);
    area.set_draw_func(move |_, cr, w, h| {
        // Four modules of quiet zone, as scanners expect.
        let total = width as f64 + 8.0;
        let side = (w.min(h) as f64 / total).floor().max(1.0);
        let offset_x = (w as f64 - side * total) / 2.0;
        let offset_y = (h as f64 - side * total) / 2.0;
        cr.set_source_rgb(1.0, 1.0, 1.0);
        let _ = cr.paint();
        cr.set_source_rgb(0.0, 0.0, 0.0);
        for (i, cell) in cells.iter().enumerate() {
            if *cell == qrcode::Color::Dark {
                let (x, y) = ((i % width) as f64 + 4.0, (i / width) as f64 + 4.0);
                cr.rectangle(offset_x + x * side, offset_y + y * side, side, side);
            }
        }
        let _ = cr.fill();
    });
    area.upcast()
}

impl Dialog {
    fn set_progress(&self, children: &[gtk::Widget]) {
        while let Some(child) = self.progress.first_child() {
            self.progress.remove(&child);
        }
        for child in children {
            self.progress.append(child);
        }
    }

    fn working(&self, message: &str) {
        let busy = motion::busy(32);
        busy.set_halign(gtk::Align::Center);
        self.set_progress(&[busy, wrapped(message).upcast()]);
    }

    /// Starts a flow and shows the progress page.
    fn begin(self: &Rc<Self>, start: LoginStart) {
        self.cancel();
        self.protocol.set(start.protocol());
        let attempt = self.attempts.get() + 1;
        self.attempts.set(attempt);
        *self.flow.borrow_mut() = Some(Flow { id: None, early: Vec::new(), attempt });
        self.working(tr("Connecting…"));
        self.nav.push_by_tag("progress");
        let this = self.clone();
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
        if let Some(Flow { id: Some(flow), .. }) = self.flow.borrow_mut().take() {
            self.client.send(Request::LoginCancel { flow });
        }
    }

    fn failed(&self, message: &str) {
        *self.flow.borrow_mut() = None;
        let status = adw::StatusPage::new();
        status.set_icon_name(Some("dialog-warning-symbolic"));
        status.set_title(tr("Could not link the account"));
        // The description is read as markup, and this text is the network's.
        status.set_description(Some(&glib::markup_escape_text(&tr_dyn(message))));
        self.set_progress(&[status.upcast()]);
    }

    fn step(self: &Rc<Self>, flow: u64, step: &LoginStep) {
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
        match step {
            LoginStep::Working { message } => self.working(&tr_dyn(message)),
            LoginStep::OpenUrl { url } => {
                let address = gtk::Label::new(Some(url));
                address.set_wrap(true);
                address.set_wrap_mode(gtk::pango::WrapMode::Char);
                address.set_selectable(true);
                address.add_css_class("caption");
                let open = pill(tr("Open in browser"), true);
                let target = url.clone();
                let launch = move |widget: &gtk::Widget| {
                    let window = widget.root().and_downcast::<gtk::Window>();
                    gtk::UriLauncher::new(&target).launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
                };
                launch(self.progress.upcast_ref());
                open.connect_clicked(move |b| launch(b.upcast_ref()));
                self.set_progress(&[wrapped(tr("Open this address to continue:")).upcast(), address.upcast(), open.upcast()]);
            }
            LoginStep::NeedInput { prompt } => {
                // A password is typed hidden and sent as it is, spaces included.
                let secret = prompt.contains("password");
                let entry: adw::EntryRow =
                    if secret { adw::PasswordEntryRow::new().upcast() } else { adw::EntryRow::new() };
                entry.set_title(if secret { tr("Password") } else { tr("Code") });
                let send = pill(tr("Continue"), true);
                let this = self.clone();
                let field = entry.clone();
                let submit = move || {
                    let text = if secret { field.text().to_string() } else { field.text().trim().to_string() };
                    if text.is_empty() {
                        return;
                    }
                    this.working(tr("Connecting…"));
                    this.client.send(Request::LoginInput { flow, text });
                };
                let on_enter = submit.clone();
                entry.connect_entry_activated(move |_| on_enter());
                send.connect_clicked(move |_| submit());
                self.set_progress(&[wrapped(&tr_dyn(prompt)).upcast(), group(&[&entry]).upcast(), send.upcast()]);
                entry.grab_focus();
            }
            LoginStep::ShowQr { data } => {
                let hint = wrapped(if self.protocol.get() == Protocol::Telegram {
                    tr("In Telegram on your phone open Settings, Devices, Link desktop device and scan this code.")
                } else {
                    tr("In WhatsApp open Linked devices, choose Link a device and scan this code.")
                });
                self.set_progress(&[qr_widget(data), hint.upcast()]);
            }
            LoginStep::ShowPairCode { code, .. } => {
                // Shown as XXXX-XXXX, the way WhatsApp asks for it.
                let shown = if code.len() == 8 && code.is_ascii() { format!("{}-{}", &code[..4], &code[4..]) } else { code.clone() };
                let label = gtk::Label::new(Some(&shown));
                label.add_css_class("title-1");
                label.add_css_class("numeric");
                label.set_selectable(true);
                let hint = wrapped(tr(
                    "In WhatsApp open Linked devices, choose Link a device, then Link with phone number, and type this code.",
                ));
                let mut widgets: Vec<gtk::Widget> = vec![label.upcast()];
                if self.android.get() {
                    // The phone app is on this very screen: no camera can
                    // read a code here, so it is pasted or typed for the user.
                    self.dialog.clipboard().set_text(&shown);
                    (self.toast)(tr("Code copied").to_string());
                    widgets.push(
                        wrapped(tr(
                            "WhatsApp for Android runs on this device: open it and paste the code, or let Confluence type it.",
                        ))
                        .upcast(),
                    );
                    let open = pill(tr("Open WhatsApp for Android"), true);
                    open.connect_clicked(|_| {
                        glib::spawn_future_local(async {
                            run_helper(&["launch"], false).await;
                        });
                    });
                    let type_it = pill(tr("Type it for me"), false);
                    let (toast, code) = (self.toast.clone(), code.clone());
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
                    widgets.push(open.upcast());
                    widgets.push(type_it.upcast());
                } else {
                    widgets.push(hint.upcast());
                }
                self.set_progress(&widgets);
            }
            LoginStep::Done { .. } => {
                *self.flow.borrow_mut() = None;
                (self.behind)(tr("Linked").to_string());
                self.dialog.close();
            }
            LoginStep::Failed { message } => self.failed(message),
        }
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

/// Opens the dialog, at the network of the account that is linked `again` when
/// there is one, and returns the listener the window must feed with login
/// events until the dialog closes (`on_closed` tells when).
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    client: Client,
    again: Option<&Account>,
    behind: Toast,
    on_closed: impl Fn() + 'static,
) -> LoginListener {
    let dialog = adw::Dialog::new();
    dialog.set_title(tr("Add account"));
    dialog.set_content_width(440);
    dialog.set_content_height(620);
    let nav = adw::NavigationView::new();
    let overlay = adw::ToastOverlay::new();
    overlay.set_child(Some(&nav));
    dialog.set_child(Some(&overlay));
    let toast = toasts::over(&overlay, toasts::USUAL, behind.clone());
    let progress = column();
    progress.set_valign(gtk::Align::Center);
    let this =
        Rc::new(Dialog {
            dialog,
            nav,
            progress,
            client,
            flow: RefCell::new(None),
            attempts: Cell::new(0),
            toast,
            behind,
            android: Cell::new(false),
            protocol: Cell::new(Protocol::Demo),
        });

    // Protocol choice.
    let matrix = choice(tr("Matrix"), tr("Any Matrix homeserver"));
    let beeper = choice(tr("Beeper"), tr("Matrix with Beeper's bridges"));
    let whatsapp = choice(tr("WhatsApp"), tr("Direct, as a linked device"));
    let telegram = choice(tr("Telegram"), tr("Direct, with your phone number or a QR code"));
    let protocols = group(&[&matrix, &beeper, &whatsapp, &telegram]);
    if std::env::var_os("CONFLUENCE_DEMO").is_some() {
        let demo = choice(tr("Demo"), tr("Offline sample account"));
        let dialog = this.clone();
        demo.connect_activated(move |_| dialog.begin(LoginStart::Demo));
        protocols.add(&demo);
    }
    this.nav.add(&page(tr("What do you want to add?"), "protocols", &protocols));
    for (row, tag) in [(&matrix, "matrix"), (&beeper, "beeper"), (&whatsapp, "whatsapp"), (&telegram, "telegram")] {
        let nav = this.nav.clone();
        row.connect_activated(move |_| nav.push_by_tag(tag));
    }

    // Matrix: password or single sign-on.
    let homeserver = adw::EntryRow::new();
    homeserver.set_title(tr("Homeserver"));
    homeserver.set_text("matrix.org");
    homeserver.set_input_purpose(gtk::InputPurpose::Url);
    let user = adw::EntryRow::new();
    user.set_title(tr("User"));
    let password = adw::PasswordEntryRow::new();
    password.set_title(tr("Password"));
    let sign_in = pill(tr("Sign in"), true);
    let sso = pill(tr("Sign in with the browser"), false);
    let body = column();
    body.append(&group(&[&homeserver, &user, &password]));
    body.append(&sign_in);
    body.append(&sso);
    this.nav.add(&page(tr("Matrix"), "matrix", &body));
    {
        let (dialog, server_row, user, password) = (this.clone(), homeserver.clone(), user.clone(), password.clone());
        sign_in.connect_clicked(move |_| {
            let homeserver = &server_row;
            let (server, name) = (homeserver.text().trim().to_string(), user.text().trim().to_string());
            if server.is_empty() || name.is_empty() || password.text().is_empty() {
                return;
            }
            dialog.begin(LoginStart::MatrixPassword { homeserver: server, user: name, password: password.text().to_string() });
            // Not kept on screen longer than needed.
            password.set_text("");
        });
        let dialog = this.clone();
        sso.connect_clicked(move |_| {
            let server = homeserver.text().trim().to_string();
            if !server.is_empty() {
                dialog.begin(LoginStart::MatrixSso { homeserver: server });
            }
        });
    }

    // Beeper: e-mail, then the code it sends.
    let email = adw::EntryRow::new();
    email.set_title(tr("E-mail"));
    email.set_input_purpose(gtk::InputPurpose::Email);
    let send_code = pill(tr("Send code"), true);
    let body = column();
    body.append(&group(&[&email]));
    body.append(&send_code);
    this.nav.add(&page(tr("Beeper"), "beeper", &body));
    {
        let (dialog, field) = (this.clone(), email.clone());
        let submit = move || {
            let address = field.text().trim().to_string();
            if address.contains('@') {
                dialog.begin(LoginStart::Beeper { email: address });
            }
        };
        let on_enter = submit.clone();
        email.connect_entry_activated(move |_| on_enter());
        send_code.connect_clicked(move |_| submit());
    }

    // WhatsApp: QR code or phone-number code.
    let by_qr = choice(tr("Link with a QR code"), tr("Scan it from WhatsApp on your phone"));
    let by_code = choice(tr("Link with the phone number"), tr("Type a code in WhatsApp on your phone"));
    let ways = group(&[&by_qr, &by_code]);
    if android_helper().is_some() {
        let by_android = choice(tr("Link from Android on this device"), tr("Uses WhatsApp inside Waydroid or Andromeda"));
        let dialog = this.clone();
        by_android.connect_activated(move |_| {
            dialog.android.set(true);
            dialog.nav.push_by_tag("whatsapp-phone");
        });
        ways.add(&by_android);
    }
    this.nav.add(&page(tr("WhatsApp"), "whatsapp", &ways));
    let dialog = this.clone();
    by_qr.connect_activated(move |_| dialog.begin(LoginStart::WhatsappQr));
    let dialog = this.clone();
    by_code.connect_activated(move |_| {
        dialog.android.set(false);
        dialog.nav.push_by_tag("whatsapp-phone");
    });

    let phone = adw::EntryRow::new();
    phone.set_title(tr("Phone number with country code"));
    phone.set_input_purpose(gtk::InputPurpose::Phone);
    let get_code = pill(tr("Get code"), true);
    let body = column();
    body.append(&group(&[&phone]));
    body.append(&get_code);
    this.nav.add(&page(tr("WhatsApp"), "whatsapp-phone", &body));
    {
        let (dialog, field) = (this.clone(), phone.clone());
        let submit = move || {
            let digits: String = field.text().chars().filter(char::is_ascii_digit).collect();
            if digits.len() >= 7 {
                dialog.begin(LoginStart::WhatsappCode { phone: digits });
            }
        };
        let on_enter = submit.clone();
        phone.connect_entry_activated(move |_| on_enter());
        get_code.connect_clicked(move |_| submit());
    }

    // Telegram: phone number or QR code, and the credentials Telegram asks
    // every program for.
    let tg_phone = adw::EntryRow::new();
    tg_phone.set_title(tr("Phone number with country code"));
    tg_phone.set_input_purpose(gtk::InputPurpose::Phone);
    let tg_code = pill(tr("Get code"), false);
    let tg_qr = pill(tr("Sign in with a QR code"), true);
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
    let where_from = wrapped(tr(
        "Telegram asks every program for its own credentials. Get yours at my.telegram.org, under API development tools.",
    ));
    where_from.add_css_class("caption");
    where_from.add_css_class("dim-label");
    let own = gtk::Box::new(gtk::Orientation::Vertical, 12);
    own.append(&group(&[&credentials]));
    own.append(&where_from);
    let or_phone = wrapped(tr("Or with your phone number:"));
    or_phone.add_css_class("dim-label");
    let body = column();
    body.append(&own);
    body.append(&tg_qr);
    body.append(&or_phone);
    body.append(&group(&[&tg_phone]));
    body.append(&tg_code);
    this.nav.add(&page(tr("Telegram"), "telegram", &body));
    {
        // The credentials are asked for only while the service has none:
        // built into the program or remembered, they stay out of sight.
        let (client, own) = (this.client.clone(), own.clone());
        glib::spawn_future_local(async move {
            if let Ok(Reply::Flag { value: true }) = client.request(Request::TelegramApi).await {
                own.set_visible(false);
            }
        });
    }
    {
        // The pair typed, or nothing for the service to use the one it has.
        let (id_field, hash_field) = (api_id.clone(), api_hash.clone());
        let typed = move || {
            let id = id_field.text().trim().parse::<i32>().ok();
            let hash = Some(hash_field.text().trim().to_string()).filter(|h| !h.is_empty());
            (id, hash)
        };
        let (dialog, field, pair) = (this.clone(), tg_phone.clone(), typed.clone());
        let submit = move || {
            let digits: String = field.text().chars().filter(char::is_ascii_digit).collect();
            if digits.len() >= 7 {
                let (api_id, api_hash) = pair();
                dialog.begin(LoginStart::Telegram { phone: format!("+{digits}"), api_id, api_hash });
            }
        };
        let on_enter = submit.clone();
        tg_phone.connect_entry_activated(move |_| on_enter());
        tg_code.connect_clicked(move |_| submit());
        let dialog = this.clone();
        tg_qr.connect_clicked(move |_| {
            let (api_id, api_hash) = typed();
            dialog.begin(LoginStart::TelegramQr { api_id, api_hash });
        });
    }

    let progress_page = page(tr("Add account"), "progress", &this.progress);
    this.nav.add(&progress_page);
    // Going back from the progress page abandons the flow.
    let dialog = this.clone();
    progress_page.connect_hidden(move |_| dialog.cancel());

    let dialog = this.clone();
    this.dialog.connect_closed(move |_| {
        dialog.cancel();
        on_closed();
    });
    if let Some(tag) = again.and_then(page_of) {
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
