//! A delegated surface inside Confluence. Decode only the newest frame and
//! never put images, user input or a pairing code in the filesystem.
use crate::i18n::tr;
use adw::prelude::*;
use anyhow::{Result, ensure};
use confluence_core::paths;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

fn connect(request: &Value) -> Result<UnixStream> {
    let mut socket = UnixStream::connect(paths::runtime_dir().join("official.sock"))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    writeln!(socket, "{request}")?;
    Ok(socket)
}

pub async fn status(action: &'static str) -> Option<bool> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let query = || -> Result<bool> {
            let socket = connect(&json!({"action":action}))?;
            socket.set_read_timeout(Some(Duration::from_secs(190)))?;
            let value: Value = serde_json::from_reader(socket.take(8192))?;
            ensure!(value["ok"] == true && value["allowed"] == true && value["provider"] == "confluence");
            Ok(value["hidden"].as_bool().unwrap_or(false))
        };
        let _ = tx.send_blocking(query().ok());
    });
    rx.recv().await.ok().flatten()
}

enum Frame {
    PackResult(bool),
    Pixels(i32, i32, Vec<u8>, Option<Editor>),
    Native(u64, Vec<Value>),
}

/// ARTON can present supported screens as revision-bound native controls.
/// Unknown and complex screens are rendered by the Android application.
fn native_controls(panel: &gtk::Box, revision: u64, rows: &[Value], send: &SendInput) {
    while let Some(child) = panel.first_child() {
        panel.remove(&child);
    }
    for (index, item) in rows.iter().enumerate() {
        let kind = item[0].as_str().unwrap_or("");
        let caption = item[1].as_str().unwrap_or("");
        let enabled = item[2].as_bool() == Some(true);
        let send = send.clone();
        let event = json!({"op":"activate","revision":revision,"index":index});
        let widget: gtk::Widget = match kind {
            "label" => {
                let text = gtk::Label::new(Some(caption));
                text.set_wrap(true);
                text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                text.set_xalign(0.);
                if index == 0 {
                    text.add_css_class("title-2");
                }
                text.upcast()
            }
            "progress" => {
                let bar = gtk::ProgressBar::new();
                bar.set_fraction((item[1].as_f64().unwrap_or(0.) / 100.).clamp(0., 1.));
                bar.upcast()
            }
            "choice" => {
                let Some(choices) = item[1][1].as_array() else { continue };
                let items: Vec<_> = choices.iter().map(|v| v.as_str().unwrap_or("")).collect();
                let list = gtk::DropDown::from_strings(&items);
                let current = item[1][0].as_u64().unwrap_or(0) as u32;
                list.set_selected(current);
                list.connect_selected_notify(move |d| {
                    if d.selected() != current && d.selected() < 32 {
                        let mut value = event.clone();
                        value["choice"] = json!(d.selected());
                        send(value);
                    }
                });
                list.upcast()
            }
            "button" => {
                let button = gtk::Button::new();
                let text = gtk::Label::new(Some(caption));
                text.set_wrap(true);
                button.set_child(Some(&text));
                button.add_css_class("pill");
                button.add_css_class("suggested-action");
                button.connect_clicked(move |_| send(event.clone()));
                button.upcast()
            }
            "on" | "off" | "radio-on" | "radio-off" | "switch-on" | "switch-off" | "toggle-on" | "toggle-off" => {
                let group = adw::PreferencesGroup::new();
                let toggle = adw::SwitchRow::new();
                toggle.set_use_markup(false);
                toggle.set_title(caption);
                toggle.set_active(kind.ends_with("on"));
                toggle.connect_active_notify(move |_| send(event.clone()));
                group.add(&toggle);
                group.upcast()
            }
            _ => continue,
        };
        widget.set_sensitive(enabled);
        panel.append(&widget);
    }
}

fn frame(reader: &mut impl BufRead) -> Result<Frame> {
    let mut line = String::new();
    reader.take(131072).read_line(&mut line)?;
    ensure!(line.ends_with('\n'));
    let h: Value = serde_json::from_str(&line)?;
    if h["v"] == 1 && h["ok"] == true {
        match h["result"].as_str() {
            Some("added") => return Ok(Frame::PackResult(true)),
            Some("cancelled") => return Ok(Frame::PackResult(false)),
            _ => (),
        }
    }
    if h["v"] == 1 && h["ok"] == true && h["size"] == 0 {
        let Some(revision) = h["revision"].as_u64() else {
            anyhow::bail!("Invalid revision")
        };
        let Some(rows) = h["controls"].as_array() else {
            anyhow::bail!("Missing controls")
        };
        ensure!(
            revision > 0
                && (1..=48).contains(&rows.len())
                && rows.iter().all(|r| r.as_array().is_some_and(|v| v.len() == 3))
        );
        return Ok(Frame::Native(revision, rows.clone()));
    }
    let w = h["width"].as_u64().unwrap_or(0);
    let height = h["height"].as_u64().unwrap_or(0);
    ensure!(h["v"] == 1 && h["ok"] == true && (1..=8192).contains(&w) && (1..=8192).contains(&height));
    let n = w * height * 4;
    ensure!(n <= 48 * 1024 * 1024 && h["size"] == n);
    let mut bytes = vec![0; n as usize];
    reader.read_exact(&mut bytes)?;
    Ok(Frame::Pixels(w as i32, height as i32, bytes, Editor::parse(&h)?))
}

fn point(size: (i32, i32), viewport: (i32, i32), x: f64, y: f64, clamp: bool) -> Option<(i32, i32)> {
    let (w, h) = size;
    let (vw, vh) = viewport;
    if w <= 0 || h <= 0 || vw <= 0 || vh <= 0 {
        return None;
    }
    let scale = (vw as f64 / w as f64).min(vh as f64 / h as f64);
    let inside = |x: f64, v: i32, m: i32| ((x - v as f64 / 2.) / scale + m as f64 / 2.).floor() as i32;
    let (x, y) = (inside(x, vw, w), inside(y, vh, h));
    if !clamp && (x < 0 || x >= w || y < 0 || y >= h) {
        return None;
    }
    Some((x.clamp(0, w - 1), y.clamp(0, h - 1)))
}

type SendInput = Rc<dyn Fn(Value)>;

/// Only the input purpose and a tap serial travel with the pixels. Repeated
/// frames do not summon the keyboard again after the user dismisses it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Editor {
    kind: u8,
    tap: u64,
}

impl Editor {
    fn parse(header: &Value) -> Result<Option<Self>> {
        let Some(value) = header.get("editor") else { return Ok(None) };
        let kind = value.as_u64().filter(|k| *k <= 8).ok_or_else(|| anyhow::anyhow!("Invalid editor"))?;
        let tap = header["editorTap"].as_u64().unwrap_or(0);
        Ok(Some(Self { kind: kind as u8, tap }))
    }

    fn purpose(self) -> Option<gtk::InputPurpose> {
        use gtk::InputPurpose::*;
        match self.kind {
            1 => Some(FreeForm),
            2 => Some(Password),
            3 => Some(Number),
            4 => Some(Email),
            5 => Some(Url),
            6 => Some(Phone),
            7 => Some(Pin),
            _ => None,
        }
    }
}

fn commit(text: &str, send: &SendInput) {
    if text.contains('\0') {
        return;
    }
    let mut rest = text;
    while !rest.is_empty() {
        let (part, remaining) = rest.split_at(rest.floor_char_boundary(1024));
        send(json!({"op":"text","text":part}));
        rest = remaining;
    }
}

fn erase_count(offset: i32, count: i32) -> bool {
    (1..=32).contains(&count) && offset == -count
}

struct Keyboard {
    im: gtk::IMMulticontext,
    keys: gtk::EventControllerKey,
    editor: Cell<Option<Editor>>,
    active: Cell<bool>,
}

impl Keyboard {
    fn new(picture: &gtk::Picture, button: &gtk::Button, send: SendInput) -> Rc<Self> {
        let im = gtk::IMMulticontext::new();
        im.set_client_widget(Some(picture));
        im.set_use_preedit(false);
        im.set_input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::PRIVATE);
        picture.set_focusable(true);
        let keys = gtk::EventControllerKey::new();
        picture.add_controller(keys.clone());
        let kb = Rc::new(Self { im, keys, editor: Cell::new(None), active: Cell::new(false) });
        let weak = Rc::downgrade(&kb);
        let say = send.clone();
        kb.im.connect_commit(move |_, text| {
            if weak.upgrade().is_some_and(|kb| kb.accepts() && kb.active.get()) {
                commit(text, &say);
            }
        });
        let weak = Rc::downgrade(&kb);
        let say = send.clone();
        kb.im.connect_delete_surrounding(move |_, offset, count| {
            if !erase_count(offset, count) || !weak.upgrade().is_some_and(|kb| kb.accepts() && kb.active.get()) {
                return false;
            }
            for _ in 0..count {
                say(json!({"op":"backspace"}));
            }
            true
        });
        let weak = Rc::downgrade(&kb);
        kb.keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(kb) = weak.upgrade().filter(|kb| kb.accepts()) else { return glib::Propagation::Proceed };
            if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::BackSpace => send(json!({"op":"backspace"})),
                gdk::Key::Return | gdk::Key::KP_Enter => send(json!({"op":"enter"})),
                gdk::Key::Escape | gdk::Key::Back if kb.active.get() => kb.hide(),
                _ => {
                    // Only keys the input method did not consume reach here.
                    let Some(c) = key.to_unicode().filter(|c| !c.is_control()) else { return glib::Propagation::Proceed };
                    commit(&c.to_string(), &send);
                }
            }
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(&kb);
        picture.connect_has_focus_notify(move |w| {
            if !w.has_focus() {
                if let Some(kb) = weak.upgrade() { kb.hide(); }
            }
        });
        let weak = Rc::downgrade(&kb);
        picture.connect_unmap(move |_| {
            if let Some(kb) = weak.upgrade() { kb.hide(); }
        });
        button.set_focus_on_click(false);
        let weak = Rc::downgrade(&kb);
        button.connect_clicked(move |_| {
            if let Some(kb) = weak.upgrade() {
                kb.show();
            }
        });
        kb
    }

    fn accepts(&self) -> bool {
        self.keys.widget().is_some_and(|w| w.is_mapped() && w.has_focus())
            && self.editor.get().is_none_or(|e| e.purpose().is_some())
    }

    fn hide(&self) {
        if self.active.replace(false) {
            self.im.reset();
            self.im.focus_out();
            self.keys.set_im_context(gtk::IMContext::NONE);
        }
    }

    fn show(&self) {
        let Some(w) = self.keys.widget().filter(|w| w.is_mapped()) else { return };
        let purpose = match self.editor.get() {
            None => gtk::InputPurpose::FreeForm,
            Some(e) => match e.purpose() {
                Some(p) => p,
                None => return,
            },
        };
        self.hide();
        if !w.grab_focus() { return; }
        self.im.set_input_purpose(purpose);
        self.active.set(true);
        self.keys.set_im_context(Some(&self.im));
        self.im.focus_in();
    }

    fn update(&self, editor: Option<Editor>) {
        let old = self.editor.replace(editor);
        if old == editor { return; }
        let Some(e) = editor else { return self.hide() };
        if e.kind == 8 { return; } // A temporary panel, not an input target.
        if e.purpose().is_none() {
            self.hide();
        } else if self.active.get() || (e.tap != 0 && old.is_none_or(|p| p.tap != e.tap)) {
            self.show();
        }
    }
}
fn controls(picture: &gtk::Picture, size: Rc<Cell<(i32, i32)>>, send: SendInput) {
    let drag = gtk::GestureDrag::new();
    let held = Rc::new(Cell::new(false));
    let touching = held.clone();
    let surface = send.clone();
    let touch = move |gesture: &gtk::GestureDrag, op: &str, x: f64, y: f64| {
        let Some(widget) = gesture.widget() else { return };
        if op != "down" && !touching.get() {
            return;
        }
        if let Some((x, y)) = point(size.get(), (widget.width(), widget.height()), x, y, op != "down") {
            if op == "down" {
                widget.grab_focus();
            }
            touching.set(op != "up");
            surface(json!({"op":op,"x":x,"y":y}));
        }
    };
    let cancel = held.clone();
    let cancelled = send.clone();
    drag.connect_cancel(move |_, _| {
        if cancel.replace(false) {
            cancelled(json!({"op":"cancel"}));
        }
    });
    let down = touch.clone();
    drag.connect_drag_begin(move |d, x, y| down(d, "down", x, y));
    let update = touch.clone();
    drag.connect_drag_update(move |d, x, y| {
        if let Some((a, b)) = d.start_point() {
            update(d, "move", a + x, b + y)
        }
    });
    drag.connect_drag_end(move |d, x, y| {
        if let Some((a, b)) = d.start_point() {
            touch(d, "up", a + x, b + y)
        }
    });
    picture.add_controller(drag);
}

pub fn share(parent: &impl IsA<gtk::Widget>, path: &Path) {
    present(parent, json!({"action":"share","file":path}), None);
}

pub fn add_pack(parent: &impl IsA<gtk::Widget>, name: &str, ids: Vec<String>) {
    present(parent, json!({"action":"stickers","pack":{"name":name,"ids":ids}}), None);
}

/// Asks WhatsApp about the next pack that waits for the user: of this one of the
/// library, or of any with an empty id.
pub fn approve(parent: &impl IsA<gtk::Widget>, pack: &str) {
    present(parent, json!({"action":"stickers","pack":{"source":pack}}), None);
}

pub fn open(parent: &impl IsA<gtk::Widget>) {
    present(parent, json!({"action":"layout"}), None);
}

pub fn pair(parent: &impl IsA<gtk::Widget>, code: String) -> adw::Dialog {
    present(parent, json!({"action":"pair"}), Some(code))
}

fn present(parent: &impl IsA<gtk::Widget>, request: Value, code: Option<String>) -> adw::Dialog {
    let adding_pack = request["action"] == "stickers";
    let dialog = adw::Dialog::builder()
        .content_width(460)
        .content_height(820)
        .title(tr("WhatsApp · ARTON"))
        .build();
    let view = adw::ToolbarView::new();
    let bar = adw::HeaderBar::new();
    let back = gtk::Button::from_icon_name("go-previous-symbolic");
    back.set_tooltip_text(Some(tr("Back")));
    bar.pack_start(&back);
    view.add_top_bar(&bar);
    let wait = gtk::Label::new(Some(tr("Waiting for WhatsApp in ARTON…")));
    wait.set_wrap(true);
    wait.set_justify(gtk::Justification::Center);
    wait.set_margin_start(18);
    wait.set_margin_end(18);
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_can_shrink(true);
    let overlay = gtk::Overlay::new();
    let stack = gtk::Stack::new();
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 14);
    panel.set_valign(gtk::Align::Center);
    for side in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        panel.set_property(side, 16);
    }
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_child(Some(&panel));
    stack.add_named(&picture, Some("android"));
    stack.add_named(&scroll, Some("native"));
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&wait);
    view.set_content(Some(&overlay));
    dialog.set_child(Some(&view));

    let (tx, rx) = async_channel::bounded::<Value>(64);
    let (images, display) = async_channel::bounded::<Frame>(1);
    let socket = Rc::new(RefCell::new(None::<UnixStream>));
    let ready = Rc::new(Cell::new((0, 0)));
    let source = ready.clone();
    let out = tx.clone();
    let send: SendInput = Rc::new(move |msg| {
        if source.get().0 == 0 {
            return;
        }
        if let Err(async_channel::TrySendError::Full(msg)) = out.try_send(msg) {
            if msg["op"] != "move" {
                out.close();
            }
        }
    });
    let previous = send.clone();
    back.connect_clicked(move |_| previous(json!({"op":"back"})));
    controls(&picture, ready.clone(), send.clone());
    let keyboard_button = gtk::Button::from_icon_name("input-keyboard-symbolic");
    keyboard_button.set_tooltip_text(Some(tr("Keyboard")));
    keyboard_button.set_visible(false);
    bar.pack_end(&keyboard_button);
    let keyboard = Keyboard::new(&picture, &keyboard_button, send.clone());
    let pairing = code.is_some();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    for side in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        row.set_property(side, 6);
    }
    row.set_sensitive(false);
    if let Some(code) = code {
        let action = gtk::Button::with_label(tr("Enter my code"));
        action.set_hexpand(true);
        action.add_css_class("suggested-action");
        let label = gtk::Label::new(Some(&code));
        label.add_css_class("numeric");
        let say = send.clone();
        action.connect_clicked(move |b| {
            say(json!({"op":"text","text":code}));
            b.set_sensitive(false);
        });
        row.append(&label);
        row.append(&action);
        let how = gtk::Label::new(Some(tr(
            "Choose Link with phone number in WhatsApp. Tap the code field first.",
        )));
        how.set_wrap(true);
        how.set_margin_start(8);
        how.set_margin_end(8);
        how.add_css_class("caption");
        view.add_top_bar(&how);
        view.add_bottom_bar(&row);
    }
    let pause = send.clone();
    let native = send.clone();
    stack.connect_unmap(move |_| pause(json!({"op":"pause"})));
    stack.connect_map(move |_| send(json!({"op":"resume"})));
    let stop = socket.clone();
    dialog.connect_closed(move |_| {
        tx.close();
        if let Some(stream) = stop.take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });
    let (link, linked) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let Ok(stream) = connect(&request) else { return };
        let (Ok(mut writer), Ok(stop)) = (stream.try_clone(), stream.try_clone()) else {
            return;
        };
        if link.send_blocking(stop).is_err() {
            return;
        }
        drop(link);
        std::thread::spawn(move || {
            while let Ok(msg) = rx.recv_blocking() {
                if writeln!(writer, "{msg}").is_err() {
                    break;
                }
            }
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        let mut reader = BufReader::new(stream);
        while let Ok(f) = frame(&mut reader) {
            if images.force_send(f).is_err() {
                break;
            }
        }
    });
    glib::spawn_future_local(async move {
        *socket.borrow_mut() = linked.recv().await.ok();
        let mut pack_result = None;
        while let Ok(item) = display.recv().await {
            let (w, h, bytes, editor) = match item {
                Frame::PackResult(added) => {
                    if adding_pack { pack_result = Some(added); }
                    break;
                }
                Frame::Native(revision, controls) => {
                    ready.set((-1, -1));
                    wait.set_visible(false);
                    keyboard.update(None);
                    keyboard_button.set_visible(false);
                    row.set_visible(false);
                    picture.set_paintable(gdk::Paintable::NONE);
                    native_controls(&panel, revision, &controls, &native);
                    stack.set_visible_child_name("native");
                    continue;
                }
                Frame::Pixels(w, h, bytes, editor) => (w, h, bytes, editor),
            };
            stack.set_visible_child_name("android");
            row.set_visible(pairing);
            ready.set((w, h));
            keyboard_button.set_visible(editor.is_none_or(|e| e.purpose().is_some()));
            keyboard.update(editor);
            wait.set_visible(false);
            row.set_sensitive(true);
            let texture = gdk::MemoryTexture::new(
                w,
                h,
                gdk::MemoryFormat::B8g8r8a8,
                &glib::Bytes::from_owned(bytes),
                w as usize * 4,
            );
            picture.set_paintable(Some(&texture));
        }
        stack.set_visible_child_name("android");
        while let Some(child) = panel.first_child() {
            panel.remove(&child);
        }
        keyboard.hide();
        keyboard.im.set_client_widget(gtk::Widget::NONE);
        keyboard_button.set_visible(false);
        ready.set((0, 0));
        row.set_sensitive(false);
        picture.set_paintable(gdk::Paintable::NONE);
        wait.set_text(if let Some(added) = pack_result {
            if added { tr("Pack added to WhatsApp.") } else { tr("WhatsApp did not add the pack. Check your session and try again.") }
        } else if adding_pack {
            tr("The sticker view ended. Check the pack in WhatsApp. If it did not open, check your session and update ARTON.")
        } else {
            tr("WhatsApp closed or access ended. Check Interfaces in ARTON and try again.")
        });
        wait.set_visible(true);
    });
    dialog.present(Some(parent));
    dialog
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_metadata_and_older_hosts() {
        assert_eq!(Editor::parse(&json!({})).unwrap(), None);
        assert!(Editor::parse(&json!({"editor":9})).is_err());
        let header = b"{\"v\":1,\"ok\":true,\"width\":1,\"height\":1,\"size\":4,\"editor\":7,\"editorTap\":2}\n";
        let data = [&header[..], &[0; 4]].concat();
        let Frame::Pixels(_, _, _, Some(e)) = frame(&mut &data[..]).unwrap() else { panic!() };
        assert_eq!(e.purpose(), Some(gtk::InputPurpose::Pin));
        assert_eq!(e.tap, 2);
        assert!(Editor { kind: 8, tap: 2 }.purpose().is_none());
        assert!(Editor { kind: 0, tap: 3 }.purpose().is_none());
    }

    #[test]
    fn input_preserves_unicode_and_only_erases_backwards() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let events = sent.clone();
        let send: SendInput = Rc::new(move |e| events.borrow_mut().push(e));
        let text = format!("{}👋🏽 ¡Qué tal!", "ñ".repeat(511));
        commit(&text, &send);
        commit("", &send);
        commit("a\0b", &send);
        let messages = sent.borrow();
        assert_eq!(messages.len(), 2);
        assert!(messages.iter().all(|m| m["op"] == "text" && m["text"].as_str().unwrap().len() <= 1024));
        assert_eq!(messages.iter().map(|m| m["text"].as_str().unwrap()).collect::<String>(), text);
        assert!(erase_count(-1, 1) && erase_count(-32, 32));
        assert!(!erase_count(-2, 1) && !erase_count(0, 1) && !erase_count(-33, 33));
    }

    #[test]
    fn borders_and_pointer_capture() {
        assert_eq!(point((100, 200), (200, 200), 10., 100., false), None);
        assert_eq!(point((100, 200), (200, 200), 10., 100., true), Some((0, 100)));
        assert_eq!(point((100, 200), (100, 100), 50., 50., false), Some((50, 100)));
    }
    #[test]
    fn reports_only_explicit_pack_results() {
        for (result, added) in [("added",true), ("cancelled",false)] {
            let packet = format!("{}\n", json!({"v":1,"ok":true,"result":result}));
            assert!(matches!(frame(&mut packet.as_bytes()), Ok(Frame::PackResult(got)) if added == got));
        }
        assert!(frame(&mut &b"{\"v\":1,\"ok\":false,\"result\":\"added\"}\n"[..]).is_err());
    }

    #[test]
    fn frames_are_bounded_and_exact() {
        let header = b"{\"v\":1,\"ok\":true,\"width\":1,\"height\":1,\"size\":4}\n";
        assert!(frame(&mut &header[..]).is_err());
        let data = [&header[..], &[1, 2, 3, 4]].concat();
        let Frame::Pixels(_, _, value, None) = frame(&mut &data[..]).unwrap() else {
            panic!()
        };
        assert_eq!(value, [1, 2, 3, 4]);
        let native = b"{\"v\":1,\"ok\":true,\"revision\":9,\"controls\":[[\"button\",\"Click\",true]],\"size\":0}\n";
        assert!(matches!(frame(&mut &native[..]), Ok(Frame::Native(9, _))));
        assert!(frame(&mut &b"{\"v\":1,\"ok\":true,\"width\":65535,\"height\":65535,\"size\":0}\n"[..]).is_err());
    }
}
