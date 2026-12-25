//! Widgets for one message, or for an album of several: bubble, quote, body,
//! footer and what stands under it. Its media are built in `media_tile` and
//! `voice_widget`, and its menu in `message_menu`.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::ipc::feature;
use confluence_core::model::*;

use crate::album;
use crate::audio::Player;
use crate::client::Client;
use crate::fit::{Fit, Lies, Size, Wrap};
use crate::i18n::{decimal_mark, tr, tr_dyn, trf};
use crate::message_menu;
use crate::transfers::{self, Transfers};
use crate::{media_tile, motion, pictures, voice_widget};

/// Width in characters that a line of a bubble asks for at most.
const LINE_CHARS: i32 = 36;
/// Side of the small picture in a quote.
const QUOTE_SIDE: i32 = 36;
/// What the id of a message begins with until its network gives it one.
pub const LOCAL: &str = "local-";

pub enum Action {
    /// What can be done with a message, at a point of its bubble.
    Menu { message: String, x: f64, y: f64 },
    /// Send again a message that did not leave.
    Retry(String),
    /// Go to the message with this id, which another one answers.
    Quoted(String),
    /// Hear a message, from a part of its length.
    Play { message: String, from: f64 },
    /// See the media of a message, or have its file come first.
    Open(String),
    /// See the media of a message, and with it the others around it, whether
    /// its file is here or not.
    Look(String),
    /// The picture of a message cannot be drawn.
    Unreadable(String),
}

#[derive(Clone)]
pub struct Context {
    pub client: Client,
    pub player: Rc<Player>,
    pub transfers: Rc<Transfers>,
    /// The picture of the conversation: of the other one, when it is
    /// between two.
    pub avatar: Option<gdk::Texture>,
    /// Whether incoming bubbles name their sender.
    pub group: bool,
    /// The linked accounts, for what their networks can do.
    pub accounts: Vec<Account>,
    pub on_action: Rc<dyn Fn(Action)>,
}

impl Context {
    /// What the network of an account can do.
    pub fn features(&self, account: &str) -> Features {
        self.accounts.iter().find(|a| a.id == account).map(|a| a.features).unwrap_or_default()
    }

    /// Of a message whose file is on its way out, whether its account tells
    /// how much of it has left. `None` for any other message.
    pub fn going_up(&self, m: &Message) -> Option<bool> {
        transfers::goes_up(m).then(|| self.features(&m.account).upload_progress)
    }
}

pub fn clock(ts: Timestamp) -> String {
    glib::DateTime::from_unix_local(ts / 1000)
        .and_then(|d| d.format("%H:%M"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Day of a timestamp as `(year, day of year)`, to tell when the date changes.
pub fn day_of(ts: Timestamp) -> (i32, i32) {
    glib::DateTime::from_unix_local(ts / 1000).map(|d| (d.year(), d.day_of_year())).unwrap_or((0, 0))
}

pub fn day_label(ts: Timestamp) -> String {
    let today = day_of(glib::real_time() / 1000);
    let day = day_of(ts);
    if day == today {
        tr("Today").to_string()
    } else if day.0 == today.0 && day.1 + 1 == today.1 {
        tr("Yesterday").to_string()
    } else {
        glib::DateTime::from_unix_local(ts / 1000)
            .and_then(|d| d.format("%-d %B %Y"))
            .map(|s| s.to_string())
            .unwrap_or_default()
    }
}

pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A size the way people read it: `18 kB`, `1.2 MB`.
fn sized(bytes: u64, mark: char) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let thousands = bytes / 1000 + u64::from(bytes % 1000 >= 500);
    if thousands < 1000 {
        return format!("{thousands} kB");
    }
    let mut unit = 1_000_000u64;
    for name in ["MB", "GB", "TB"] {
        // In tenths of the unit, rounded.
        let tenths = (bytes as u128 * 10 + unit as u128 / 2) / unit as u128;
        if tenths < 10_000 || name == "TB" {
            return match tenths % 10 {
                0 => format!("{} {name}", tenths / 10),
                rest => format!("{}{mark}{rest} {name}", tenths / 10),
            };
        }
        unit *= 1000;
    }
    unreachable!("the last unit takes any size")
}

pub(crate) fn size_text(bytes: u64) -> String {
    sized(bytes, decimal_mark())
}

pub fn kind_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => tr("Photo"),
        MediaKind::Video => tr("Video"),
        MediaKind::Audio => tr("Audio"),
        MediaKind::Voice => tr("Voice message"),
        MediaKind::Sticker => tr("Sticker"),
        MediaKind::File => tr("File"),
    }
}

/// Short text standing for a message when it is quoted in a reply.
pub fn summary(m: &Message) -> String {
    match &m.content {
        Content::Media(media) => match &media.caption {
            Some(c) if !c.is_empty() => c.clone(),
            _ => kind_name(media.kind).to_string(),
        },
        Content::Deleted => tr("Message deleted").to_string(),
        other => other.preview(),
    }
}

/// A text of many lines in one.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    label.set_max_width_chars(LINE_CHARS);
    label
}

fn dim_label(text: &str) -> gtk::Label {
    let label = text_label(text);
    label.add_css_class("dim-label");
    label
}

/// The downloaded file of a message's media. A path whose file is gone
/// counts as not downloaded: the cache it lives in may be emptied at any
/// time, and the file can be asked for again.
fn local_file(media: &Media) -> Option<&str> {
    media.path.as_deref().filter(|path| std::path::Path::new(path).is_file())
}

/// Whether the file of a message's media is at hand.
pub fn has_file(m: &Message) -> bool {
    matches!(&m.content, Content::Media(media) if local_file(media).is_some())
}

/// Whether the media of a message are a picture to look at. One that nobody
/// can draw is a file.
fn is_picture(media: &Media) -> bool {
    matches!(media.kind, MediaKind::Image | MediaKind::Video) && !media.path.as_deref().is_some_and(pictures::is_refused)
}

/// Puts the caption of a message under its media.
fn with_caption(body: gtk::Widget, caption: &str) -> gtk::Widget {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    column.append(&body);
    let text = text_label(caption);
    text.add_css_class("media-caption");
    column.append(&text);
    column.upcast()
}

fn media_widget(ctx: &Rc<Context>, m: &Message, media: &Media, stamp: &gtk::Widget) -> Body {
    let caption = album::caption_of(m);
    let (body, stamped): (gtk::Widget, bool) = match media.kind {
        MediaKind::Voice | MediaKind::Audio => (voice_widget::build(ctx, m, media, Some(stamp)), true),
        MediaKind::Image | MediaKind::Video if is_picture(media) => {
            (media_tile::picture(ctx, m, media, caption.is_none().then_some(stamp)), caption.is_none())
        }
        MediaKind::Sticker => {
            (media_tile::sticker(ctx, m, media).unwrap_or_else(|| dim_label(kind_name(media.kind)).upcast()), false)
        }
        _ => {
            let row = media_tile::file(ctx, m, media, kind_name(media.kind), caption.is_none().then_some(stamp));
            (row, caption.is_none())
        }
    };
    match caption {
        Some(caption) => Body { widget: with_caption(body, caption), stamped },
        None => Body { widget: body, stamped },
    }
}

/// The parts of an album, which `whole` stands for: its pictures side by side
/// and its files one under the other.
fn album_widget(ctx: &Rc<Context>, parts: &[&Message], whole: &Message, stamp: &gtk::Widget) -> Body {
    let with_media = parts.iter().filter_map(|m| match &m.content {
        Content::Media(media) => Some((*m, media)),
        _ => None,
    });
    let (pictures, files): (Vec<_>, Vec<_>) = with_media.partition(|(_, media)| is_picture(media));
    let caption = album::caption_of(whole);
    // The time goes on the last of them, or under the caption.
    let bare = caption.is_none().then_some(stamp);
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).accessible_role(gtk::AccessibleRole::Group).build();
    column.update_property(&[gtk::accessible::Property::Label(&trf("Album, {} items", &parts.len().to_string()))]);
    let last = bare.filter(|_| files.is_empty());
    match pictures[..] {
        [] => {}
        [(m, media)] => column.append(&media_tile::as_part(media_tile::picture(ctx, m, media, last), m)),
        _ => column.append(&media_tile::pictures(ctx, &pictures, last)),
    }
    for (at, (m, media)) in files.iter().enumerate() {
        let stamp = bare.filter(|_| at + 1 == files.len());
        let row = match media.kind {
            MediaKind::Voice | MediaKind::Audio => voice_widget::build(ctx, m, media, stamp),
            _ => media_tile::file(ctx, m, media, kind_name(media.kind), stamp),
        };
        column.append(&media_tile::as_part(row, m));
    }
    match caption {
        Some(caption) => Body { widget: with_caption(column.upcast(), caption), stamped: false },
        None => Body { widget: column.upcast(), stamped: true },
    }
}

/// What a message says, and whether its time went in there.
struct Body {
    widget: gtk::Widget,
    stamped: bool,
}

impl From<gtk::Widget> for Body {
    fn from(widget: gtk::Widget) -> Body {
        Body { widget, stamped: false }
    }
}

/// The time of a message, and for one's own what became of it. That it was
/// edited goes above that where there is little room.
fn stamp(m: &Message) -> gtk::Widget {
    let small = |text: &str| {
        let label = gtk::Label::new(Some(text));
        label.add_css_class("caption");
        label.add_css_class("dim-label");
        label
    };
    let whole = Wrap::new(4, Lies::AtEnd);
    if m.edited {
        whole.append(&small(&format!("{} ·", tr("edited"))));
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    whole.append(&row);
    row.append(&small(&clock(m.ts)));
    if m.outgoing && matches!(&m.content, Content::Media(media) if media.kind == MediaKind::Voice) {
        // It lights up once the other side has listened.
        let heard = gtk::Image::from_icon_name("audio-input-microphone-symbolic");
        heard.set_pixel_size(14);
        heard.add_css_class(if m.played { "accent" } else { "dim-label" });
        row.append(&heard);
    }
    if let Some(mark) = status_mark(m) {
        row.append(&mark);
    }
    whole.upcast()
}

/// A small line under a bubble of one's own.
fn line_beneath(text: &str, class: &str) -> gtk::Label {
    let label = text_label(text);
    label.set_halign(gtk::Align::End);
    label.set_justify(gtk::Justification::Right);
    label.add_css_class("caption");
    label.add_css_class(class);
    label
}

/// That a message did not leave, or some parts of an album, and why, as far as
/// anybody knows. A tap sends it again where that is possible.
fn not_sent(ctx: &Context, parts: &[&Message]) -> gtk::Widget {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.add_css_class("beneath");
    let failed = || parts.iter().filter(|m| m.status == Delivery::Failed);
    let again: Vec<String> =
        failed().filter(|m| message_menu::can_retry(m, ctx.client.has(feature::RESEND))).map(|m| m.id.clone()).collect();
    if !again.is_empty() {
        let label = gtk::Label::new(Some(tr("Not sent. Tap to retry")));
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        // In one line wherever there is room for it.
        label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
        label.set_justify(gtk::Justification::Right);
        let button = gtk::Button::new();
        button.set_child(Some(&label));
        button.set_halign(gtk::Align::End);
        for class in ["flat", "error", "retry"] {
            button.add_css_class(class);
        }
        let on_action = ctx.on_action.clone();
        button.connect_clicked(move |_| again.iter().for_each(|id| on_action(Action::Retry(id.clone()))));
        column.append(&button);
    } else {
        column.append(&line_beneath(tr("Not sent"), "error"));
    }
    if let Some(reason) = failed().find_map(|m| m.error.as_deref().filter(|reason| !reason.is_empty())) {
        column.append(&line_beneath(&tr_dyn(reason), "dim-label"));
    }
    column.upcast()
}

/// What a message that has not left waits for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Wait {
    Connection,
    /// It leaves after this many seconds.
    Seconds(u64),
    /// It leaves at this time.
    Until(Timestamp),
}

/// What the message waits for at the time `now`, if it does.
fn wait_of(send: Option<&SendState>, now: Timestamp) -> Option<Wait> {
    let send = send.filter(|send| send.phase == SendPhase::Waiting)?;
    let at = send.at.filter(|_| send.code != fail::OFFLINE);
    Some(match (at, send.code.as_str()) {
        (None, _) => Wait::Connection,
        // The second that has begun is still to wait for.
        (Some(at), fail::RATE | fail::SLOW_MODE) => Wait::Seconds((at.saturating_sub(now).max(0) as u64).div_ceil(1000)),
        (Some(at), _) => Wait::Until(at),
    })
}

fn wait_text(wait: Wait) -> String {
    match wait {
        Wait::Connection => tr("Waiting for connection").to_string(),
        Wait::Seconds(left) => trf("Sends in {}", &duration(left * 1000)),
        Wait::Until(at) => trf("Sends at {}", &clock(at)),
    }
}

/// What a message waits for, in a line that counts down where there are
/// seconds to count.
fn waiting(m: &Message) -> Option<gtk::Widget> {
    let now = || glib::real_time() / 1000;
    let wait = wait_of(m.send.as_ref(), now())?;
    let label = line_beneath(&wait_text(wait), "dim-label");
    label.add_css_class("beneath");
    if matches!(wait, Wait::Seconds(left) if left > 0) {
        label.add_css_class("numeric");
        let (weak, send) = (label.downgrade(), m.send.clone());
        glib::timeout_add_seconds_local(1, move || {
            // The service says when it has left; until then the line stays.
            let (Some(label), Some(wait)) = (weak.upgrade(), wait_of(send.as_ref(), now())) else {
                return glib::ControlFlow::Break;
            };
            label.set_text(&wait_text(wait));
            if wait == Wait::Seconds(0) { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }
    Some(label.upcast())
}

/// The sign for how far a message of the user's own got, and the class with
/// its colour.
pub fn delivery_mark(status: Delivery) -> (&'static str, Option<&'static str>) {
    match status {
        Delivery::Pending => ("◷", None),
        Delivery::Sent => ("✓", None),
        Delivery::Delivered => ("✓✓", None),
        Delivery::Read => ("✓✓", Some("accent")),
        Delivery::Failed => ("⚠", Some("error")),
    }
}

fn status_mark(m: &Message) -> Option<gtk::Label> {
    if !m.outgoing {
        return None;
    }
    let (text, class) = delivery_mark(m.status);
    let label = gtk::Label::new(Some(text));
    label.add_css_class("caption");
    if let Some(class) = class {
        label.add_css_class(class);
    }
    if m.status == Delivery::Failed {
        label.set_tooltip_text(Some(tr("Not sent")));
    }
    Some(label)
}

/// What a quote shows of the message that is answered.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Quote {
    who: String,
    what: String,
    /// Files of a small picture of it, the best one first.
    pictures: Vec<String>,
    /// Whether a tap goes there: it is, or was, in this conversation.
    leads: bool,
}

/// What to show of the message that `m` answers: `quoted` when it is loaded,
/// or else what `m` itself knows of it.
fn quote_of(m: &Message, quoted: Option<&Message>) -> Quote {
    // Only a part of it may have been quoted.
    let part = m.reply.as_ref().and_then(|reply| reply.quote.clone()).filter(|part| !part.is_empty());
    if let Some(q) = quoted {
        let who = if q.outgoing { tr("You").to_string() } else { q.sender_name.clone() };
        let pictures = match &q.content {
            Content::Media(media) => {
                let drawn = matches!(media.kind, MediaKind::Image | MediaKind::Sticker);
                let refused = media.path.as_deref().is_some_and(pictures::is_refused);
                media.thumbnail.iter().chain(media.path.iter().filter(|_| drawn && !refused)).cloned().collect()
            }
            _ => Vec::new(),
        };
        return Quote { who, what: part.unwrap_or_else(|| summary(q)), pictures, leads: true };
    }
    match &m.reply {
        Some(reply) => {
            let what = if reply.gone {
                tr("Message deleted").to_string()
            } else if let Some(said) = part.or_else(|| Some(reply.text.clone())).filter(|text| !text.is_empty()) {
                said
            } else {
                reply.kind.map_or(tr("Message not loaded"), kind_name).to_string()
            };
            Quote {
                who: reply.sender_name.clone(),
                what,
                pictures: reply.thumbnail.iter().cloned().collect(),
                leads: !reply.gone && reply.chat.is_none(),
            }
        }
        None => Quote { who: String::new(), what: tr("Message not loaded").to_string(), pictures: Vec::new(), leads: true },
    }
}

/// A small square with the first of these pictures that is there.
fn quote_picture(files: &[String]) -> Option<gtk::Widget> {
    let file = files.iter().find(|file| std::path::Path::new(file).is_file())?.clone();
    let picture = gtk::Picture::new();
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.set_overflow(gtk::Overflow::Hidden);
    picture.add_css_class("quote-picture");
    let side = QUOTE_SIDE as u32 * 3;
    if let Some(kept) = pictures::kept(&file, side) {
        picture.set_paintable(Some(&kept.texture));
    } else {
        let weak = picture.downgrade();
        glib::spawn_future_local(async move {
            let fitted = pictures::fitted(&file, side).await;
            if let (Some(picture), Some(fitted)) = (weak.upgrade(), fitted) {
                picture.set_paintable(Some(&fitted.texture));
                motion::fade(&picture);
            }
        });
    }
    let size = Size::Line { least: QUOTE_SIDE, most: QUOTE_SIDE, height: QUOTE_SIDE };
    let held = Fit::new(&picture, size);
    held.set_valign(gtk::Align::Center);
    Some(held.upcast())
}

/// The message that `m` answers, over its own text. A tap goes there.
fn quote_box(ctx: &Context, m: &Message, id: &str, quoted: Option<&Message>) -> gtk::Widget {
    let shown = quote_of(m, quoted);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    let line = |text: &str, class: &str| {
        let label = gtk::Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_max_width_chars(30);
        label.add_css_class(class);
        label
    };
    if !shown.who.is_empty() {
        text.append(&line(&shown.who, "caption-heading"));
    }
    // One line: what it answers may have many.
    text.append(&line(&one_line(&shown.what), "caption"));
    let quote = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    quote.add_css_class("quote");
    if let Some(picture) = quote_picture(&shown.pictures) {
        quote.append(&picture);
    }
    quote.append(&text);
    if shown.leads {
        quote.set_cursor_from_name(Some("pointer"));
        let tap = gtk::GestureClick::new();
        let (on_action, id) = (ctx.on_action.clone(), id.to_string());
        tap.connect_released(move |_, _, _, _| on_action(Action::Quoted(id.clone())));
        quote.add_controller(tap);
    }
    quote.upcast()
}

/// The part of an album at a point of its bubble.
fn part_at(bubble: &gtk::Widget, x: f64, y: f64) -> Option<String> {
    let mut at = bubble.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(widget) = at.filter(|widget| widget != bubble) {
        if widget.has_css_class(media_tile::PART) {
            return Some(widget.widget_name().to_string());
        }
        at = widget.parent();
    }
    None
}

/// Has a long press and the other button of a mouse open the menu of a
/// message. In an album it is that of the part under the pointer, and beside
/// them of the one that has the caption.
fn opens_menu(widget: &impl IsA<gtk::Widget>, ctx: &Context, parts: &[&Message]) {
    let open = {
        let told = parts.iter().find(|m| album::caption_of(m).is_some()).or(parts.first());
        let (on_action, told, bubble) = (ctx.on_action.clone(), told.map(|m| m.id.clone()), widget.as_ref().downgrade());
        move |x, y| {
            let part = bubble.upgrade().and_then(|bubble| part_at(&bubble, x, y));
            if let Some(message) = part.or_else(|| told.clone()) {
                on_action(Action::Menu { message, x, y });
            }
        }
    };
    let long_press = gtk::GestureLongPress::new();
    // Before the buttons in there, which take a finger at once and leave
    // nothing for later.
    long_press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let open_long = open.clone();
    long_press.connect_pressed(move |g, x, y| {
        // Letting go afterwards must not press what lies under it.
        g.set_state(gtk::EventSequenceState::Claimed);
        open_long(x, y);
    });
    widget.add_controller(long_press);
    let right_click = gtk::GestureClick::new();
    right_click.set_button(gdk::BUTTON_SECONDARY);
    right_click.connect_pressed(move |_, _, x, y| open(x, y));
    widget.add_controller(right_click);
}

/// One reaction and how many gave it.
fn reaction(r: &Reaction) -> gtk::Widget {
    let count = if r.count > 1 { format!(" {}", r.count) } else { String::new() };
    if r.emoji.starts_with("emoji:") {
        // One of the network's own pictures, which are not shown here: a sign
        // stands for it, and not its name.
        let chip = gtk::Box::builder().spacing(4).accessible_role(gtk::AccessibleRole::Img).build();
        chip.update_property(&[gtk::accessible::Property::Label(&format!("{}{count}", tr("Custom emoji")))]);
        chip.append(&gtk::Image::from_icon_name("face-smile-symbolic"));
        if !count.is_empty() {
            chip.append(&gtk::Label::new(Some(count.trim_start())));
        }
        return chip.upcast();
    }
    let chip = gtk::Label::new(Some(&format!("{}{count}", r.emoji)));
    // On some networks a reaction is any text.
    chip.set_ellipsize(pango::EllipsizeMode::End);
    chip.set_max_width_chars(16);
    chip.upcast()
}

/// Builds what shows a message, or the album of several. `quoted` is the
/// message it replies to, when that one is loaded.
pub fn build(parts: &[&Message], ctx: &Rc<Context>, quoted: Option<&Message>) -> gtk::Widget {
    let whole;
    let m = match parts {
        [m] => *m,
        _ => {
            whole = album::together(parts);
            &whole
        }
    };
    // Service lines sit centred, without a bubble.
    let service = match &m.content {
        Content::Notice { body } => Some(body.clone()),
        Content::Call { video, missed, duration_ms, .. } => Some(match (missed, video) {
            (true, true) => tr("Missed video call").to_string(),
            (true, false) => tr("Missed call").to_string(),
            (false, _) => {
                let name = if *video { tr("Video call") } else { tr("Voice call") };
                match duration_ms {
                    Some(ms) => format!("{name} · {}", duration(*ms)),
                    None => name.to_string(),
                }
            }
        }),
        _ => None,
    };
    if let Some(text) = service {
        let label = gtk::Label::new(Some(&format!("{text} · {}", clock(m.ts))));
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_justify(gtk::Justification::Center);
        label.add_css_class("service-line");
        label.add_css_class("caption");
        label.set_halign(gtk::Align::Center);
        return label.upcast();
    }

    let bubble = gtk::Box::new(gtk::Orientation::Vertical, 4);
    bubble.add_css_class("bubble");
    let is = |is: fn(&Media) -> bool| parts.iter().any(|m| matches!(&m.content, Content::Media(media) if is(media)));
    if is(|media| media.kind == MediaKind::Sticker) {
        // A sticker stands on its own, without the bubble's background.
        bubble.add_css_class("sticker");
    } else if is(is_picture) {
        // A picture goes up to the edges.
        bubble.add_css_class("media");
    }
    bubble.add_css_class(if m.outgoing { "mine" } else { "theirs" });
    bubble.set_halign(if m.outgoing { gtk::Align::End } else { gtk::Align::Start });
    if m.outgoing {
        bubble.set_margin_start(40);
    } else {
        bubble.set_margin_end(40);
    }

    if ctx.group && !m.outgoing && !m.sender_name.is_empty() {
        let name = gtk::Label::new(Some(&m.sender_name));
        name.set_xalign(0.0);
        name.set_ellipsize(pango::EllipsizeMode::End);
        name.set_max_width_chars(LINE_CHARS);
        name.add_css_class("sender-name");
        name.add_css_class("caption-heading");
        name.add_css_class("accent");
        bubble.append(&name);
    }

    if let Some(id) = &m.reply_to {
        bubble.append(&quote_box(ctx, m, id, quoted));
    }

    let stamp = stamp(m);
    let body: Body = match &m.content {
        Content::Text { body } => text_label(body).upcast::<gtk::Widget>().into(),
        Content::Media(_) if parts.len() > 1 => album_widget(ctx, parts, m, &stamp),
        Content::Media(media) => media_widget(ctx, m, media, &stamp),
        Content::Deleted => {
            let label = dim_label(tr("Message deleted"));
            label.add_css_class("deleted");
            label.upcast::<gtk::Widget>().into()
        }
        Content::Unsupported { description } => dim_label(&tr_dyn(description)).upcast::<gtk::Widget>().into(),
        Content::Notice { .. } | Content::Call { .. } => unreachable!("service lines returned above"),
        _ => dim_label(&m.content.preview()).upcast::<gtk::Widget>().into(),
    };
    bubble.append(&body.widget);

    // Many reactions go on in another line.
    let footer = Wrap::new(4, Lies::AtEnd);
    footer.add_css_class("bubble-footer");
    footer.set_halign(gtk::Align::End);
    for r in &m.reactions {
        let chip = reaction(r);
        chip.add_css_class("reaction");
        if r.mine {
            chip.add_css_class("mine");
        }
        footer.append(&chip);
    }
    if !body.stamped {
        footer.append(&stamp);
    }
    if !body.stamped || !m.reactions.is_empty() {
        bubble.append(&footer);
    }
    let beneath = match m.status {
        Delivery::Failed if m.outgoing => Some(not_sent(ctx, parts)),
        _ => waiting(m),
    };
    let all: gtk::Widget = match beneath {
        Some(beneath) => {
            let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
            column.append(&bubble);
            column.append(&beneath);
            column.upcast()
        }
        None => bubble.upcast(),
    };
    if !matches!(m.content, Content::Deleted) {
        opens_menu(&all, ctx, parts);
    }
    all
}

/// Who is writing or recording a voice message. Somebody who records is not
/// told of as writing too, and what is recorded goes first.
pub fn activity_text(typing: &[String], recording: &[String], group: bool) -> String {
    match recording {
        [] => {}
        [one] => return trf("{} is recording a voice message…", one),
        many => return trf("{} are recording voice messages…", &many.join(", ")),
    }
    match typing {
        [] => String::new(),
        [one] if group => trf("{} is typing…", one),
        _ => tr("typing…").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture_message(path: Option<&str>) -> Message {
        Message {
            account: "a".into(),
            chat: "c".into(),
            id: "m".into(),
            sender: "s".into(),
            sender_name: "S".into(),
            outgoing: false,
            ts: 1,
            content: Content::Media(Media {
                kind: MediaKind::Image,
                mime: "image/png".into(),
                file_name: None,
                size: None,
                caption: None,
                duration_ms: None,
                width: None,
                height: None,
                waveform: Vec::new(),
                path: path.map(str::to_string),
                thumbnail: None,
                ..Default::default()
            }),
            reply_to: None,
            reactions: Vec::new(),
            status: Delivery::default(),
            edited: false,
            played: false,
            error: None,
            mention: false,
            order: 0,
            replaces: None,
            ..Default::default()
        }
    }

    #[test]
    fn what_a_message_waits_for() {
        let says = |code: &str, at: Option<Timestamp>, now| {
            let send = SendState { phase: SendPhase::Waiting, code: code.into(), at, ..Default::default() };
            wait_of(Some(&send), now)
        };
        assert_eq!(says(fail::OFFLINE, None, 0), Some(Wait::Connection));
        // Offline has no time that means anything.
        assert_eq!(says(fail::OFFLINE, Some(9000), 0), Some(Wait::Connection));
        for code in [fail::RATE, fail::SLOW_MODE] {
            assert_eq!(says(code, Some(9000), 0), Some(Wait::Seconds(9)));
            assert_eq!(says(code, Some(9000), 8001), Some(Wait::Seconds(1)));
            assert_eq!(says(code, Some(9000), 9000), Some(Wait::Seconds(0)));
            assert_eq!(says(code, Some(9000), 20_000), Some(Wait::Seconds(0)));
            assert_eq!(says(code, None, 0), Some(Wait::Connection));
        }
        assert_eq!(says(fail::UPLOAD, Some(9000), 0), Some(Wait::Until(9000)));
        assert_eq!(says("something new", None, 0), Some(Wait::Connection));
        // Nothing is said of any other message.
        assert_eq!(wait_of(None, 0), None);
        for phase in [SendPhase::Queued, SendPhase::Uploading, SendPhase::Sending, SendPhase::Scheduled, SendPhase::Failed] {
            assert_eq!(wait_of(Some(&SendState { phase, at: Some(9000), ..Default::default() }), 0), None);
        }
        assert_eq!(wait_text(Wait::Seconds(75)), trf("Sends in {}", "1:15"));
    }

    #[test]
    fn a_quote_shows_the_original_or_what_is_known_of_it() {
        let original = |outgoing| Message {
            outgoing,
            sender_name: "Ana".into(),
            content: Content::Text { body: "See you at 8".into() },
            ..Default::default()
        };
        let known = ReplyPreview { sender_name: "Ana".into(), text: "See you".into(), ..Default::default() };
        let answers = |reply: Option<ReplyPreview>| Message { reply_to: Some("q".into()), reply, ..Default::default() };

        let quote = quote_of(&answers(Some(known.clone())), Some(&original(false)));
        assert_eq!((quote.who.as_str(), quote.what.as_str(), quote.leads), ("Ana", "See you at 8", true));
        assert_eq!(quote_of(&answers(None), Some(&original(true))).who, tr("You"));
        // Not loaded: what the message says itself.
        let quote = quote_of(&answers(Some(known.clone())), None);
        assert_eq!((quote.who.as_str(), quote.what.as_str(), quote.leads), ("Ana", "See you", true));
        // Nothing is known.
        let quote = quote_of(&answers(None), None);
        assert_eq!((quote.who.as_str(), quote.what.as_str(), quote.leads), ("", tr("Message not loaded"), true));
        // A picture without words, with its small picture.
        let picture = ReplyPreview {
            text: String::new(),
            kind: Some(MediaKind::Image),
            thumbnail: Some("/t".into()),
            ..known.clone()
        };
        let quote = quote_of(&answers(Some(picture)), None);
        assert_eq!((quote.what.as_str(), quote.pictures), (tr("Photo"), vec!["/t".to_string()]));
        // Only a part of it was quoted, whether the rest is here or not.
        let part = ReplyPreview { quote: Some("at 8".into()), ..known.clone() };
        assert_eq!(quote_of(&answers(Some(part.clone())), None).what, "at 8");
        assert_eq!(quote_of(&answers(Some(part)), Some(&original(false))).what, "at 8");
        // Deleted, or in another chat: there is nowhere to go here.
        let gone = quote_of(&answers(Some(ReplyPreview { gone: true, text: String::new(), ..known.clone() })), None);
        assert_eq!((gone.what.as_str(), gone.leads), (tr("Message deleted"), false));
        assert!(!quote_of(&answers(Some(ReplyPreview { chat: Some("d".into()), ..known })), None).leads);
    }

    #[test]
    fn recording_goes_before_writing() {
        let name = |name: &str| vec![name.to_string()];
        let ana = trf("{} is recording a voice message…", "Ana");
        assert_eq!(activity_text(&name("Ana"), &name("Ana"), false), ana);
        assert_eq!(activity_text(&name("Luis"), &name("Ana"), true), ana);
        let both = ["Ana".to_string(), "Luis".to_string()];
        assert_eq!(activity_text(&[], &both, true), trf("{} are recording voice messages…", "Ana, Luis"));
        assert_eq!(activity_text(&name("Ana"), &[], true), trf("{} is typing…", "Ana"));
        assert_eq!(activity_text(&name("Ana"), &[], false), tr("typing…"));
        assert_eq!(activity_text(&[], &[], true), "");
    }

    #[test]
    fn a_file_that_was_cleaned_away_is_not_here() {
        let file = std::env::temp_dir().join(format!("confluence-bubbles-{}.png", std::process::id()));
        std::fs::write(&file, b"picture").unwrap();
        let downloaded = picture_message(file.to_str());
        assert!(has_file(&downloaded));

        // The cache was emptied: the message still names the file.
        std::fs::remove_file(&file).unwrap();
        assert!(!has_file(&downloaded));
        assert!(!has_file(&picture_message(None)));
    }

    #[test]
    fn size_text_rounds() {
        assert_eq!(sized(0, ','), "0 B");
        assert_eq!(sized(999, ','), "999 B");
        assert_eq!(sized(18_000, ','), "18 kB");
        assert_eq!(sized(18_499, ','), "18 kB");
        assert_eq!(sized(18_500, ','), "19 kB");
        assert_eq!(sized(1_240_000, ','), "1,2 MB");
        assert_eq!(sized(1_250_000, '.'), "1.3 MB");
        assert_eq!(sized(62_914_560, ','), "62,9 MB");
        // A round number needs no decimal.
        assert_eq!(sized(12_000_000, ','), "12 MB");
        // Rounding up to the next unit takes its name too.
        assert_eq!(sized(999_499, ','), "999 kB");
        assert_eq!(sized(999_600, ','), "1 MB");
        assert_eq!(sized(999_960_000, ','), "1 GB");
        assert_eq!(sized(2_500_000_000, '.'), "2.5 GB");
        assert_eq!(sized(u64::MAX, '.'), "18446744.1 TB");
    }
}
