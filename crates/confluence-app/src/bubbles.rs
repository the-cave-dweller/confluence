//! Widgets for one message, or for an album of several: bubble, quote, body,
//! link, reactions, footer and what stands under it. Its media are built in
//! `media_tile` and `voice_widget`, and its menu in `message_menu`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::ipc::feature;
use confluence_core::model::*;

use crate::album;
use crate::appearance::Manner;
use crate::audio::Player;
use crate::client::Client;
use crate::fit::{Ended, Fit, Lies, Size, Snug, Wrap};
use crate::i18n::{decimal_mark, tr, tr_dyn, trf};
use crate::message_menu;
use crate::previews::{self, Card, Previews};
use crate::senders::Place;
use crate::tail::Tailed;
use crate::transfers::{self, Transfers};
use crate::{links, media_tile, motion, pictures, senders, voice_widget};

/// Width in characters that a line of a bubble asks for at most.
const LINE_CHARS: i32 = 60;
/// Side of the small picture in a quote.
const QUOTE_SIDE: i32 = 36;
/// The same of a reaction that is a picture.
const REACTION_SIDE: i32 = 18;
/// Side of the face beside a bubble, and the room between the two.
const FACE: i32 = 32;
const FACE_GAP: i32 = 6;
/// The picture of a link: its width in a bubble with room for it, and its
/// height at most.
const LINK_PICTURE: (i32, i32) = (264, 160);
/// Width that the reactions to a picture ask for at most, that of the
/// narrowest one.
const UNDER_PICTURE: i32 = 220;
/// Room between two reactions in a line, and between two lines of them.
const REACTION_GAP: (i32, i32) = (4, 8);
/// Longest side it is read at.
pub const LINK_PICTURE_SIDE: u32 = 800;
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
    /// Give a message a reaction, or take it back.
    React { message: String, emoji: String },
    /// Open a link.
    Link(String),
}

type FaceOf = Rc<dyn Fn(&str) -> Option<gdk::Texture>>;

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
    /// Whether they have the face of who sent them beside them.
    pub faces: bool,
    /// Whether bubbles have a tail outside of them.
    pub tails: bool,
    /// The picture of somebody in the conversation, by what a message calls
    /// its sender, as far as the network tells.
    pub face_of: FaceOf,
    /// What the links look like.
    pub previews: Rc<RefCell<Previews>>,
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

/// How a day is told of, as of another one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Told {
    Today,
    Yesterday,
    /// It is of this last week: its name is enough.
    Weekday,
    /// It is of the same year.
    Date,
    Year,
}

/// How the day of `when` is told of at the time `now`.
fn told(when: &glib::DateTime, now: &glib::DateTime) -> Told {
    let day = |of: &glib::DateTime| (of.year(), of.day_of_year());
    let before = |days: i32| now.add_days(-days).is_ok_and(|then| day(&then) == day(when));
    match (0..=6).find(|days| before(*days)) {
        Some(0) => Told::Today,
        Some(1) => Told::Yesterday,
        Some(_) => Told::Weekday,
        None if when.year() == now.year() => Told::Date,
        None => Told::Year,
    }
}

pub fn day_label(ts: Timestamp) -> String {
    let (Ok(when), Ok(now)) = (glib::DateTime::from_unix_local(ts / 1000), glib::DateTime::now_local()) else {
        return String::new();
    };
    let format = match told(&when, &now) {
        Told::Today => return tr("Today").to_string(),
        Told::Yesterday => return tr("Yesterday").to_string(),
        Told::Weekday => "%A",
        Told::Date => tr("%-d %B"),
        Told::Year => tr("%-d %B %Y"),
    };
    capital(&when.format(format).map(|s| s.to_string()).unwrap_or_default())
}

/// A text that stands on its own: some languages write the days of the week in
/// small letters.
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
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

/// What somebody wrote, with links that open when they are tapped.
fn written(ctx: &Context, text: &str) -> gtk::Label {
    let label = text_label(text);
    if let Some(markup) = links::markup(text) {
        let on_action = ctx.on_action.clone();
        links::show(&label, &markup, move |link| on_action(Action::Link(link.to_string())));
    }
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

/// A text, with the time of its message at its end when that goes there.
fn ended(text: gtk::Label, stamp: Option<&gtk::Widget>) -> gtk::Widget {
    match stamp {
        Some(stamp) => Ended::new(&text, stamp).upcast(),
        None => text.upcast(),
    }
}

/// Puts the caption of a message under its media. Under a picture it goes on
/// in another line where that ends.
fn with_caption(ctx: &Context, body: gtk::Widget, caption: &str, picture: bool, stamp: Option<&gtk::Widget>) -> gtk::Widget {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    column.append(&body);
    let text = written(ctx, caption);
    if picture {
        text.set_max_width_chars(1);
    }
    let text = ended(text, stamp);
    text.add_css_class("media-caption");
    if stamp.is_some() {
        text.add_css_class("ends");
    }
    column.append(&text);
    column.upcast()
}

/// `last` is whether nothing else goes under it but the time.
fn media_widget(ctx: &Rc<Context>, m: &Message, media: &Media, stamp: &gtk::Widget, last: bool) -> Body {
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
        Some(caption) => {
            let end = (last && !stamped).then_some(stamp);
            Body { widget: with_caption(ctx, body, caption, is_picture(media), end), stamped: stamped || end.is_some() }
        }
        None => Body { widget: body, stamped },
    }
}

/// The parts of an album: its pictures side by side and its files one under
/// the other. `ends` is whether nothing else goes under it but the time.
fn album_widget<'a>(ctx: &Rc<Context>, parts: &[&'a Message], stamp: &gtk::Widget, ends: bool) -> Body {
    let with_media = parts.iter().filter_map(|m| match &m.content {
        Content::Media(media) => Some((*m, media)),
        _ => None,
    });
    let (pictures, files): (Vec<_>, Vec<_>) = with_media.partition(|(_, media)| is_picture(media));
    let messages = |parts: &[(&'a Message, &'a Media)]| parts.iter().map(|(m, _)| *m).collect::<Vec<_>>();
    let (own, caption) = album::captions(&messages(&pictures), &messages(&files));
    // The time goes on the last of them, or under the caption.
    let bare = (caption.is_none() && own.last().is_none_or(Option::is_none)).then_some(stamp);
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
        let row = match own[at] {
            Some(caption) => with_caption(ctx, row, caption, !pictures.is_empty(), None),
            None => row,
        };
        column.append(&media_tile::as_part(row, m));
    }
    let stamped = bare.is_some();
    match caption {
        Some(caption) => {
            let end = (ends && !stamped).then_some(stamp);
            Body { widget: with_caption(ctx, column.upcast(), caption, !pictures.is_empty(), end), stamped: stamped || end.is_some() }
        }
        None => Body { widget: column.upcast(), stamped },
    }
}

/// What a message says, and whether its time went in there.
struct Body {
    widget: gtk::Widget,
    stamped: bool,
}

/// What of the time and the marks of a message is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shows {
    time: bool,
    mark: bool,
}

/// Of the bubbles that belong together the last one shows the time for all of
/// them, unless every one `always` does. The others say what became of them
/// when it is something else than of the `last` one.
pub fn shows(place: Place, always: bool, status: Delivery, last: Delivery) -> Shows {
    let time = always || place.ends();
    Shows { time, mark: time || status != last || status == Delivery::Failed }
}

/// The time of a message, and for one's own what became of it.
struct Stamp {
    whole: gtk::Widget,
    edited: Option<gtk::Label>,
    row: gtk::Box,
    time: gtk::Label,
    heard: bool,
    mark: Option<gtk::Image>,
}

impl Stamp {
    /// That it was edited, or heard, is told of any message.
    fn show(&self, shows: Shows) {
        self.time.set_visible(shows.time);
        let mark = self.mark.as_ref().is_some_and(|_| shows.mark);
        if let Some(sign) = &self.mark {
            sign.set_visible(mark);
        }
        let row = shows.time || mark || self.heard;
        self.row.set_visible(row);
        if let Some(edited) = &self.edited {
            let text = tr("edited");
            edited.set_text(&if row { format!("{text} ·") } else { text.to_string() });
        }
        self.whole.set_visible(row || self.edited.is_some());
    }
}

/// That it was edited goes above the rest where there is little room.
fn stamp(m: &Message) -> Stamp {
    let small = |text: &str| {
        let label = gtk::Label::new(Some(text));
        label.add_css_class("caption");
        label.add_css_class("dim-label");
        label
    };
    let whole = Wrap::new(4, Lies::AtEnd);
    whole.add_css_class("stamp");
    let edited = m.edited.then(|| small(&format!("{} ·", tr("edited"))));
    if let Some(edited) = &edited {
        whole.append(edited);
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    whole.append(&row);
    let time = small(&clock(m.ts));
    row.append(&time);
    let heard = m.outgoing && matches!(&m.content, Content::Media(media) if media.kind == MediaKind::Voice);
    if heard {
        // It lights up once the other side has listened.
        let heard = gtk::Image::from_icon_name("audio-input-microphone-symbolic");
        heard.set_pixel_size(14);
        heard.add_css_class(if m.played { "accent" } else { "dim-label" });
        row.append(&heard);
    }
    let mark = m.outgoing.then(|| {
        let mark = gtk::Image::new();
        mark.set_pixel_size(14);
        show_delivery(&mark, m.status);
        row.append(&mark);
        mark
    });
    Stamp { whole: whole.upcast(), edited, row, time, heard, mark }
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

/// The sign for how far a message of the user's own got, the class with its
/// colour, and what it says.
fn delivery_mark(status: Delivery) -> (&'static str, &'static str, &'static str) {
    match status {
        Delivery::Pending => ("confluence-clock-symbolic", "dim-label", "Sending"),
        Delivery::Sent => ("confluence-check-symbolic", "dim-label", "Sent"),
        Delivery::Delivered => ("confluence-checks-symbolic", "dim-label", "Delivered"),
        Delivery::Read => ("confluence-checks-symbolic", "accent", "Read"),
        Delivery::Failed => ("dialog-warning-symbolic", "error", "Not sent"),
    }
}

/// Whether all that happened to a message is that it got further: its mark is
/// another, and the rest of its bubble stays as it is. What did not leave, or
/// waits, or is on its way out with a file, has more to show than the mark.
pub fn is_further(before: &Message, now: &Message) -> bool {
    let shows_more = |m: &Message| m.status == Delivery::Failed || wait_of(m.send.as_ref(), 0).is_some() || transfers::goes_up(m);
    if shows_more(before) || shows_more(now) {
        return false;
    }
    let same = Message { status: now.status, send: now.send.clone(), replaces: now.replaces.clone(), ..before.clone() };
    same == *now
}

/// Has a picture show that sign, in place of the one it had.
pub fn show_delivery(mark: &gtk::Image, status: Delivery) {
    let (icon, class, says) = delivery_mark(status);
    mark.set_icon_name(Some(icon));
    for other in ["dim-label", "accent", "error"] {
        if other == class {
            mark.add_css_class(other);
        } else {
            mark.remove_css_class(other);
        }
    }
    mark.update_property(&[gtk::accessible::Property::Label(tr(says))]);
    mark.set_tooltip_text((status == Delivery::Failed).then(|| tr(says)));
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

/// The files that show what a message is, the best one first.
fn pictures_of(m: &Message) -> Vec<String> {
    let Content::Media(media) = &m.content else { return Vec::new() };
    let drawn = matches!(media.kind, MediaKind::Image | MediaKind::Sticker);
    let refused = media.path.as_deref().is_some_and(pictures::is_refused);
    media.thumbnail.iter().chain(media.path.iter().filter(|_| drawn && !refused)).cloned().collect()
}

/// The picture of a message as a quote has it, if it has one.
pub fn small_picture_of(m: &Message) -> Option<gtk::Widget> {
    small_picture(&pictures_of(m), QUOTE_SIDE)
}

/// What to show of the message that `m` answers: `quoted` when it is loaded,
/// or else what `m` itself knows of it.
fn quote_of(m: &Message, quoted: Option<&Message>) -> Quote {
    // Only a part of it may have been quoted.
    let part = m.reply.as_ref().and_then(|reply| reply.quote.clone()).filter(|part| !part.is_empty());
    if let Some(q) = quoted {
        let who = if q.outgoing { tr("You").to_string() } else { q.sender_name.clone() };
        return Quote { who, what: part.unwrap_or_else(|| summary(q)), pictures: pictures_of(q), leads: true };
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

/// A picture that fills its place, once the file is read.
fn filled(file: &str, side: u32) -> gtk::Picture {
    let picture = gtk::Picture::new();
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.set_overflow(gtk::Overflow::Hidden);
    if let Some(kept) = pictures::kept(file, side) {
        picture.set_paintable(Some(&kept.texture));
    } else {
        let (weak, file) = (picture.downgrade(), file.to_string());
        glib::spawn_future_local(async move {
            let fitted = pictures::fitted(&file, side).await;
            if let (Some(picture), Some(fitted)) = (weak.upgrade(), fitted) {
                picture.set_paintable(Some(&fitted.texture));
                motion::fade(&picture);
            }
        });
    }
    picture
}

/// A small square with the first of these pictures that is there.
fn small_picture(files: &[String], side: i32) -> Option<gtk::Widget> {
    let file = files.iter().find(|file| std::path::Path::new(file).is_file())?;
    let picture = filled(file, side as u32 * 3);
    picture.add_css_class("quote-picture");
    let held = Fit::new(&picture, Size::Line { least: side, most: side, height: side });
    held.set_valign(gtk::Align::Center);
    Some(held.upcast())
}

/// A text that goes on in so many lines at most.
fn short_label(text: &str, class: &str, lines: i32) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.set_max_width_chars(30);
    if lines > 1 {
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_lines(lines);
    }
    label.add_css_class(class);
    label
}

/// The message that another one answers, as far as it is known.
#[derive(Default)]
pub struct Quoted<'a> {
    /// All of it, when it is loaded.
    pub message: Option<&'a Message>,
    /// What messages call who sent it, unless that is the user.
    pub sender: Option<String>,
}

/// What says in a quote who wrote what is quoted: its bar, and the name in it.
pub struct QuoteColor {
    quote: gtk::Box,
    name: gtk::Label,
    class: RefCell<Option<String>>,
}

impl QuoteColor {
    /// `name` stands in `quote`, which has the bar.
    pub fn new(quote: &gtk::Box, name: &gtk::Label) -> QuoteColor {
        name.add_css_class("accent");
        QuoteColor { quote: quote.clone(), name: name.clone(), class: RefCell::default() }
    }

    /// Gives it the colour of who that is, by what messages call them. Without
    /// anybody it has that of the theme.
    pub fn is_of(&self, sender: Option<&str>) {
        let class = sender.map(senders::class_of);
        let before = self.class.replace(class.clone());
        if before == class {
            return;
        }
        match &before {
            Some(class) => {
                self.name.remove_css_class(class);
                self.quote.remove_css_class(class);
            }
            None => self.name.remove_css_class("accent"),
        }
        match &class {
            Some(class) => {
                self.name.add_css_class(class);
                self.quote.add_css_class(class);
            }
            None => self.name.add_css_class("accent"),
        }
    }
}

/// Shows a quote. `sender` is what messages call who wrote that, unless it is
/// the user.
fn show_quote(shown: &Quote, sender: Option<&str>) -> (gtk::Box, Option<QuoteColor>) {
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    let quote = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    quote.add_css_class("quote");
    let color = (!shown.who.is_empty()).then(|| {
        let name = short_label(&shown.who, "caption-heading", 1);
        text.append(&name);
        let color = QuoteColor::new(&quote, &name);
        color.is_of(sender);
        color
    });
    // What it answers may have many lines.
    text.append(&short_label(&one_line(&shown.what), "caption", 2));
    if let Some(picture) = small_picture(&shown.pictures, QUOTE_SIDE) {
        quote.append(&picture);
    }
    quote.append(&text);
    (quote, color)
}

/// The message that `m` answers, over its own text. A tap goes there.
fn quote_box(ctx: &Context, m: &Message, id: &str, quoted: &Quoted) -> (gtk::Widget, Option<QuoteColor>) {
    let shown = quote_of(m, quoted.message);
    let (quote, color) = show_quote(&shown, quoted.sender.as_deref());
    if shown.leads {
        quote.set_cursor_from_name(Some("pointer"));
        let tap = gtk::GestureClick::new();
        let (on_action, id) = (ctx.on_action.clone(), id.to_string());
        tap.connect_released(move |_, _, _, _| on_action(Action::Quoted(id.clone())));
        quote.add_controller(tap);
    }
    (quote.upcast(), color)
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
    // Before a text with links in it, which has a menu of its own.
    right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
    right_click.connect_pressed(move |g, _, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        open(x, y);
    });
    widget.add_controller(right_click);
}

/// The reactions that were not there before, or not as many times.
fn new_reactions<'a>(before: &[Reaction], now: &'a [Reaction]) -> Vec<&'a str> {
    let count = |emoji: &str| before.iter().find(|r| r.emoji == emoji).map_or(0, |r| r.count);
    now.iter().filter(|r| r.count > count(&r.emoji)).map(|r| r.emoji.as_str()).collect()
}

/// One reaction and how many gave it.
fn reaction(r: &Reaction) -> gtk::Button {
    let face = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    face.add_css_class("face");
    let button = gtk::Button::new();
    button.set_child(Some(&face));
    let own = r.emoji.starts_with("emoji:");
    if own {
        // One of the network's own pictures. A sign stands for one that is
        // not here, and not its name.
        let files: Vec<String> = r.picture.iter().cloned().collect();
        let sign = || gtk::Image::from_icon_name("face-smile-symbolic").upcast();
        face.append(&small_picture(&files, REACTION_SIDE).unwrap_or_else(sign));
    } else {
        let sign = gtk::Label::new(Some(&r.emoji));
        // On some networks a reaction is any text.
        sign.set_ellipsize(pango::EllipsizeMode::End);
        sign.set_max_width_chars(16);
        face.append(&sign);
    }
    if r.count > 1 {
        face.append(&gtk::Label::new(Some(&r.count.to_string())));
    }
    let name = if own { tr("Custom emoji") } else { &r.emoji };
    button.update_property(&[gtk::accessible::Property::Label(&format!("{name} {}", r.count))]);
    let pressed = if r.mine { gtk::AccessibleTristate::True } else { gtk::AccessibleTristate::False };
    button.update_state(&[gtk::accessible::State::Pressed(pressed)]);
    button.add_css_class("reaction");
    button.set_widget_name(&r.emoji);
    if r.mine {
        button.add_css_class("mine");
    }
    button
}

/// The reactions to a message, or to an album, which `whole` stands for. A tap
/// on one gives it too, or takes it back.
fn reactions(ctx: &Context, parts: &[&Message], whole: &Message) -> gtk::Widget {
    // Many go on in another line, and under a picture where that ends.
    let row = Wrap::with_lines(REACTION_GAP.0, REACTION_GAP.1, Lies::AtStart);
    if parts.iter().any(|m| matches!(&m.content, Content::Media(media) if is_picture(media))) {
        row.ask_at_most(UNDER_PICTURE);
    }
    row.add_css_class("reactions");
    for r in &whole.reactions {
        let button = reaction(r);
        match album::reacted(parts, &r.emoji).filter(|m| message_menu::can_react(m)) {
            Some(m) => {
                let (on_action, message, emoji) = (ctx.on_action.clone(), m.id.clone(), r.emoji.clone());
                button.connect_clicked(move |_| on_action(Action::React { message: message.clone(), emoji: emoji.clone() }));
            }
            None => {
                button.set_can_target(false);
                button.set_focusable(false);
            }
        }
        row.append(&button);
    }
    row.upcast()
}

/// What the link of a message leads to. A tap opens what was written there,
/// whatever the page says that its address is.
fn link_card(ctx: &Context, link: &str, card: &Card) -> gtk::Widget {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let Card { preview, picture } = card;
    let there = |text: &Option<String>| text.as_deref().map(one_line).filter(|text| !text.is_empty());
    if let Some(site) = there(&preview.site) {
        let site = short_label(&site, "caption", 1);
        site.add_css_class("accent");
        column.append(&site);
    }
    if let Some(title) = there(&preview.title) {
        column.append(&short_label(&title, "heading", 2));
    }
    if let Some(description) = there(&preview.description) {
        column.append(&short_label(&description, "caption", 3));
    }
    // It may have been cleaned away since.
    let file = preview.image.as_deref().filter(|file| std::path::Path::new(file).is_file());
    if let (Some(file), Some((width, height))) = (file, *picture) {
        let image = filled(file, LINK_PICTURE_SIDE);
        image.add_css_class("quote-picture");
        let (most, tall) = LINK_PICTURE;
        let own = (f64::from(most) * f64::from(height) / f64::from(width.max(1))).round() as i32;
        let frame = Fit::new(&image, Size::Line { least: 0, most, height: own.clamp(1, tall) });
        frame.set_margin_top(4);
        column.append(&frame);
    }
    let button = gtk::Button::new();
    button.set_child(Some(&column));
    for class in ["flat", "link-card"] {
        button.add_css_class(class);
    }
    let (on_action, link) = (ctx.on_action.clone(), link.to_string());
    button.connect_clicked(move |_| on_action(Action::Link(link.clone())));
    links::only_taps(&button);
    button.upcast()
}

/// What of a bubble depends on those around it, and what changes in it without
/// another one being built.
pub struct Grouped {
    /// The bubble itself: a row has a face beside it, or a line below.
    pub bubble: gtk::Box,
    name: Option<gtk::Label>,
    stamp: Stamp,
    tail: Option<Tailed>,
    /// What became of the message.
    status: Cell<Delivery>,
    reactions: Vec<Reaction>,
    now: Cell<Option<(Place, Shows)>>,
}

impl Grouped {
    pub fn status(&self) -> Delivery {
        self.status.get()
    }

    /// The message got further. Nothing but its mark is another.
    pub fn becomes(&self, status: Delivery) {
        if self.status.replace(status) == status {
            return;
        }
        if let Some(mark) = &self.stamp.mark {
            show_delivery(mark, status);
            motion::fade(mark);
        }
    }

    /// It took the place of the bubble that showed the message before: what is
    /// new in it is seen to be.
    pub fn follows(&self, before: &Grouped) {
        if let Some(mark) = self.stamp.mark.as_ref().filter(|_| before.status != self.status) {
            motion::fade(mark);
        }
        let new = new_reactions(&before.reactions, &self.reactions);
        if !new.is_empty() {
            motion::each(self.bubble.upcast_ref(), "reaction", &mut |pill| {
                if new.contains(&pill.widget_name().as_str()) {
                    motion::pop(pill);
                }
            });
        }
    }

    /// Whether it is made for another place, and will have another height.
    pub fn changes(&self, place: Place, shows: Shows) -> bool {
        self.now.get() != Some((place, shows))
    }

    /// Has it look as it does in that place.
    pub fn lie(&self, place: Place, shows: Shows) {
        if let Some((before, _)) = self.now.replace(Some((place, shows))) {
            self.bubble.remove_css_class(before.class());
        }
        self.bubble.add_css_class(place.class());
        if let Some(name) = &self.name {
            name.set_visible(place.begins());
        }
        if let Some(tail) = &self.tail {
            tail.show_tail(place.ends());
        }
        self.stamp.show(shows);
    }
}

/// What shows a message in its row.
pub struct Shown {
    pub widget: gtk::Widget,
    /// Where the face of who sent it goes, in a group.
    pub face: Option<adw::Bin>,
    /// The colour of what it quotes, if that has a name.
    pub quote: Option<QuoteColor>,
    /// Unless it is a line without a bubble.
    pub group: Option<Grouped>,
}

/// The face of somebody, for the place beside a bubble.
pub fn face(name: &str, picture: Option<&gdk::Texture>) -> adw::Avatar {
    let face = adw::Avatar::new(FACE, Some(name), true);
    face.set_custom_image(picture);
    face
}

/// Puts a bubble beside the place for a face, which it leaves free as well
/// where there is none.
fn beside_face(bubble: gtk::Widget) -> Shown {
    let face = adw::Bin::new();
    face.set_size_request(FACE, -1);
    face.set_valign(gtk::Align::End);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, FACE_GAP);
    row.append(&face);
    row.append(&bubble);
    Shown { widget: row.upcast(), face: Some(face), quote: None, group: None }
}

/// Who sent a message, over it.
fn name_label(m: &Message) -> gtk::Label {
    let name = gtk::Label::new(Some(&m.sender_name));
    name.set_xalign(0.0);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.set_max_width_chars(LINE_CHARS);
    name.add_css_class("sender-name");
    name.add_css_class("caption-heading");
    name.add_css_class(&senders::class_of(&m.sender));
    name
}

/// A bubble that only shows what they look like: with a text or a voice message,
/// and the text that it answers. It is of no conversation, and nothing in it does
/// anything.
pub fn sample(m: &Message, quoted: Option<&Message>, place: Place, manner: Manner) -> gtk::Widget {
    let bubble = gtk::Box::new(gtk::Orientation::Vertical, 4);
    for class in ["bubble", if m.outgoing { "mine" } else { "theirs" }, place.class()] {
        bubble.add_css_class(class);
    }
    if !m.outgoing && place.begins() {
        bubble.append(&name_label(m));
    }
    if let Some(q) = quoted {
        bubble.append(&show_quote(&quote_of(m, Some(q)), (!q.outgoing).then_some(q.sender.as_str())).0);
    }
    let stamp = stamp(m);
    stamp.show(shows(place, manner.times, m.status, m.status));
    let body = match &m.content {
        Content::Media(media) => voice_widget::sample(media, &stamp.whole),
        content => ended(text_label(&content.preview()), Some(&stamp.whole)),
    };
    bubble.append(&body);
    let held: gtk::Widget = Snug::new(&bubble).upcast();
    if !manner.tails {
        return held;
    }
    let tail = Tailed::new(&held, m.outgoing, false);
    tail.show_tail(place.ends());
    tail.upcast()
}

/// The bubble of somebody who is writing: three dots, at the left where the
/// message will be.
pub fn writing(ctx: &Context) -> gtk::Widget {
    let bubble = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for class in ["bubble", "theirs", Place::Single.class()] {
        bubble.add_css_class(class);
    }
    bubble.append(&motion::typing_dots());
    let held: gtk::Widget = Snug::new(&bubble).upcast();
    let tail = ctx.tails.then(|| Tailed::new(&held, false, false));
    if let Some(tail) = &tail {
        tail.show_tail(true);
    }
    let held = tail.map_or(held, |tail| tail.upcast());
    held.set_halign(gtk::Align::Start);
    held.set_margin_top(8);
    if ctx.faces {
        held.set_margin_start(FACE + FACE_GAP);
    }
    held
}

/// Builds what shows a message, or the album of several. `quoted` is the
/// message it replies to.
pub fn build(parts: &[&Message], ctx: &Rc<Context>, quoted: &Quoted) -> Shown {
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
        Content::Notice { body } => Some(tr_dyn(body)),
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
        return Shown { widget: label.upcast(), face: None, quote: None, group: None };
    }

    let bubble = gtk::Box::new(gtk::Orientation::Vertical, 4);
    bubble.add_css_class("bubble");
    let is = |is: fn(&Media) -> bool| parts.iter().any(|m| matches!(&m.content, Content::Media(media) if is(media)));
    let sticker = is(|media| media.kind == MediaKind::Sticker);
    if sticker {
        // A sticker stands on its own, without the bubble's background.
        bubble.add_css_class("sticker");
    } else if is(is_picture) {
        // A picture goes up to the edges.
        bubble.add_css_class("media");
    }
    bubble.add_css_class(if m.outgoing { "mine" } else { "theirs" });
    // It has its own width and no more, and is as high as it is then: with all
    // of the row its text would need fewer lines, and be told to have them.
    let held: gtk::Widget = Snug::new(&bubble).upcast();
    let tail = ctx.tails.then(|| Tailed::new(&held, m.outgoing, sticker));
    let held = tail.as_ref().map_or(held, |tail| tail.clone().upcast());
    held.set_halign(if m.outgoing { gtk::Align::End } else { gtk::Align::Start });
    let faced = ctx.faces && !m.outgoing;
    if m.outgoing {
        held.set_margin_start(40);
    } else {
        held.set_margin_end(if faced { 24 } else { 40 });
    }

    let name = (ctx.group && !m.outgoing && !m.sender_name.is_empty()).then(|| {
        let name = name_label(m);
        bubble.append(&name);
        name
    });

    let quote = m.reply_to.as_ref().and_then(|id| {
        let (quote, color) = quote_box(ctx, m, id, quoted);
        bubble.append(&quote);
        color
    });

    let stamp = stamp(m);
    let card = previews::link_of(m).and_then(|link| Some(link_card(ctx, link, ctx.previews.borrow().card_of(m)?)));
    // The time goes at the end of a text that nothing else comes after.
    let last = card.is_none() && m.reactions.is_empty();
    let text = |label: gtk::Label| Body { widget: ended(label, last.then_some(&stamp.whole)), stamped: last };
    let body: Body = match &m.content {
        Content::Text { body } => text(written(ctx, body)),
        Content::Media(_) if parts.len() > 1 => album_widget(ctx, parts, &stamp.whole, last),
        Content::Media(media) => media_widget(ctx, m, media, &stamp.whole, last),
        Content::Deleted => {
            let label = dim_label(tr("Message deleted"));
            label.add_css_class("deleted");
            text(label)
        }
        Content::Unsupported { description } => text(dim_label(&tr_dyn(description))),
        Content::Notice { .. } | Content::Call { .. } => unreachable!("service lines returned above"),
        _ => text(dim_label(&m.content.preview())),
    };
    bubble.append(&body.widget);

    if let Some(card) = card {
        bubble.append(&card);
    }
    if !m.reactions.is_empty() {
        bubble.append(&reactions(ctx, parts, m));
    }
    if !body.stamped {
        stamp.whole.add_css_class("bubble-footer");
        stamp.whole.set_halign(gtk::Align::End);
        bubble.append(&stamp.whole);
    }
    let (status, reactions) = (Cell::new(m.status), m.reactions.clone());
    let group = Some(Grouped { bubble, name, stamp, tail, status, reactions, now: Cell::new(None) });
    let beneath = match m.status {
        Delivery::Failed if m.outgoing => Some(not_sent(ctx, parts)),
        _ => waiting(m),
    };
    let all = match beneath {
        Some(beneath) => {
            let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
            column.append(&held);
            column.append(&beneath);
            Shown { widget: column.upcast(), face: None, quote, group }
        }
        None if faced => Shown { quote, group, ..beside_face(held) },
        None => Shown { widget: held, face: None, quote, group },
    };
    if !matches!(m.content, Content::Deleted) {
        opens_menu(&all.widget, ctx, parts);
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

    fn sent(status: Delivery) -> Message {
        Message { outgoing: true, status, ..picture_message(Some("/files/one.png")) }
    }

    #[test]
    fn a_tick_changes_nothing_but_the_mark() {
        assert!(is_further(&sent(Delivery::Sent), &sent(Delivery::Delivered)));
        assert!(is_further(&sent(Delivery::Delivered), &sent(Delivery::Read)));
        // The same message is told again under the name it had before.
        let named = Message { replaces: Some("local-1".into()), ..sent(Delivery::Sent) };
        assert!(is_further(&named, &sent(Delivery::Read)));
        assert!(is_further(&sent(Delivery::Sent), &Message { status: Delivery::Read, ..named }));
        // What comes with another thing to show is another bubble.
        let edited = Message { edited: true, ..sent(Delivery::Read) };
        assert!(!is_further(&sent(Delivery::Sent), &edited));
        let liked = Message { reactions: vec![given("👍", 1)], ..sent(Delivery::Read) };
        assert!(!is_further(&sent(Delivery::Sent), &liked));
    }

    #[test]
    fn what_replaces_a_message_under_way_is_built_again() {
        let text = |id: &str, status| Message { id: id.into(), content: Content::Text { body: "Hi".into() }, ..sent(status) };
        // It is another message for all that works the bubble.
        let arrived = Message { replaces: Some("local-1".into()), ..text("m1", Delivery::Sent) };
        assert!(!is_further(&text("local-1", Delivery::Pending), &arrived));
        // The clock goes in its place when the name was known.
        assert!(is_further(&text("m1", Delivery::Pending), &text("m1", Delivery::Sent)));
        // A file on its way out has its ring, and one that failed its line.
        assert!(!is_further(&sent(Delivery::Pending), &sent(Delivery::Sent)));
        assert!(!is_further(&text("m1", Delivery::Pending), &text("m1", Delivery::Failed)));
        assert!(!is_further(&text("m1", Delivery::Failed), &text("m1", Delivery::Sent)));
        let waits = SendState { phase: SendPhase::Waiting, at: None, attempts: 1, code: String::new(), retry: false };
        let waits = Message { send: Some(waits), ..text("m1", Delivery::Pending) };
        assert!(!is_further(&text("m1", Delivery::Pending), &waits));
    }

    fn given(emoji: &str, count: u32) -> Reaction {
        Reaction { emoji: emoji.into(), count, ..Default::default() }
    }

    #[test]
    fn only_reactions_that_grew_are_new() {
        let before = [given("👍", 2), given("❤️", 1)];
        assert_eq!(new_reactions(&before, &[given("👍", 2), given("❤️", 1), given("😂", 1)]), ["😂"]);
        assert_eq!(new_reactions(&before, &[given("👍", 3), given("❤️", 1)]), ["👍"]);
        assert!(new_reactions(&before, &[given("👍", 1)]).is_empty());
        assert!(new_reactions(&before, &before).is_empty());
        assert_eq!(new_reactions(&[], &before), ["👍", "❤️"]);
    }

    #[test]
    fn a_day_is_told_of_the_shorter_the_nearer_it_is() {
        // Whatever the zone of who runs this: days are counted there.
        let at = |year, month, day, hour| glib::DateTime::from_local(year, month, day, hour, 30, 0.0).unwrap();
        let now = at(2026, 1, 1, 0);
        // The year before ended yesterday.
        assert_eq!(told(&at(2026, 1, 1, 23), &now), Told::Today);
        assert_eq!(told(&at(2025, 12, 31, 23), &now), Told::Yesterday);
        assert_eq!(told(&at(2025, 12, 31, 0), &now), Told::Yesterday);
        assert_eq!(told(&at(2025, 12, 30, 23), &now), Told::Weekday);
        // A week ago it was a day of the same name.
        assert_eq!(told(&at(2025, 12, 26, 0), &now), Told::Weekday);
        assert_eq!(told(&at(2025, 12, 25, 23), &now), Told::Year);
        assert_eq!(told(&at(2025, 1, 1, 12), &now), Told::Year);
        let now = at(2026, 12, 31, 12);
        assert_eq!([told(&at(2026, 12, 25, 12), &now), told(&at(2026, 12, 24, 12), &now)], [Told::Weekday, Told::Date]);
        assert_eq!([told(&at(2026, 1, 1, 0), &now), told(&at(2025, 12, 31, 12), &now)], [Told::Date, Told::Year]);
        // A clock that is ahead somewhere else.
        assert_eq!([told(&at(2027, 1, 1, 0), &now), told(&at(2027, 1, 2, 0), &now)], [Told::Year, Told::Year]);
        // After the last day of a February of 29.
        assert_eq!(told(&at(2028, 2, 29, 12), &at(2028, 3, 1, 1)), Told::Yesterday);
    }

    #[test]
    fn a_label_begins_with_a_capital() {
        assert_eq!(["martes", "3 de diciembre", "época", ""].map(capital), ["Martes", "3 de diciembre", "Época", ""]);
    }

    #[test]
    fn the_last_of_a_group_tells_the_time() {
        use Delivery::*;
        let all = |time, mark| Shows { time, mark };
        for place in [Place::Single, Place::Last] {
            assert_eq!(shows(place, false, Sent, Sent), all(true, true));
        }
        for place in [Place::First, Place::Middle] {
            assert_eq!(shows(place, false, Read, Read), all(false, false));
            // Something else became of it than of the last one.
            assert_eq!(shows(place, false, Read, Delivered), all(false, true));
            assert_eq!(shows(place, false, Pending, Sent), all(false, true));
            // One that did not leave always says so.
            assert_eq!(shows(place, false, Failed, Failed), all(false, true));
            assert_eq!(shows(place, true, Read, Read), all(true, true));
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
