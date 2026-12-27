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
    Pixels(i32, i32, Vec<u8>),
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
    Ok(Frame::Pixels(w as i32, height as i32, bytes))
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
fn controls(picture: &gtk::Picture, size: Rc<Cell<(i32, i32)>>, send: SendInput) {
    let drag = gtk::GestureDrag::new();
    let held = Rc::new(Cell::new(false));
    let touch = move |gesture: &gtk::GestureDrag, op: &str, x: f64, y: f64| {
        let Some(widget) = gesture.widget() else { return };
        if op != "down" && !held.get() {
            return;
        }
        if let Some((x, y)) = point(size.get(), (widget.width(), widget.height()), x, y, op != "down") {
            held.set(op != "up");
            send(json!({"op":op,"x":x,"y":y}));
        }
    };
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
    } else {
        let keyboard = gtk::Entry::new();
        keyboard.set_hexpand(true);
        keyboard.set_width_chars(4);
        keyboard.set_placeholder_text(Some(tr("Text for the selected field")));
        let say = send.clone();
        keyboard.connect_activate(move |e| {
            let text = e.text();
            if !text.is_empty() {
                let mut rest = text.as_str();
                while !rest.is_empty() {
                    let (part, remaining) = rest.split_at(rest.floor_char_boundary(1024));
                    say(json!({"op":"text","text":part}));
                    rest = remaining;
                }
                e.set_text("");
            }
        });
        row.append(&keyboard);
        let type_it = gtk::Button::from_icon_name("insert-text-symbolic");
        type_it.set_tooltip_text(Some(tr("Insert text")));
        type_it.connect_clicked(move |_| keyboard.emit_activate());
        row.append(&type_it);
        for (icon, name, op) in [
            ("edit-clear-symbolic", tr("Backspace"), "backspace"),
            ("keyboard-enter-symbolic", tr("Enter"), "enter"),
        ] {
            let button = gtk::Button::from_icon_name(icon);
            button.set_tooltip_text(Some(name));
            let send = send.clone();
            button.connect_clicked(move |_| send(json!({"op":op})));
            row.append(&button);
        }
    }
    view.add_bottom_bar(&row);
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
            let (w, h, bytes) = match item {
                Frame::PackResult(added) => {
                    if adding_pack { pack_result = Some(added); }
                    break;
                }
                Frame::Native(revision, controls) => {
                    ready.set((-1, -1));
                    wait.set_visible(false);
                    row.set_visible(false);
                    picture.set_paintable(gdk::Paintable::NONE);
                    native_controls(&panel, revision, &controls, &native);
                    stack.set_visible_child_name("native");
                    continue;
                }
                Frame::Pixels(w, h, bytes) => (w, h, bytes),
            };
            stack.set_visible_child_name("android");
            row.set_visible(true);
            ready.set((w, h));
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
        let Frame::Pixels(_, _, value) = frame(&mut &data[..]).unwrap() else {
            panic!()
        };
        assert_eq!(value, [1, 2, 3, 4]);
        let native = b"{\"v\":1,\"ok\":true,\"revision\":9,\"controls\":[[\"button\",\"Click\",true]],\"size\":0}\n";
        assert!(matches!(frame(&mut &native[..]), Ok(Frame::Native(9, _))));
        assert!(frame(&mut &b"{\"v\":1,\"ok\":true,\"width\":65535,\"height\":65535,\"size\":0}\n"[..]).is_err());
    }
}
