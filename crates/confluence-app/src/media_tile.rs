//! Pictures, videos, albums of them, files and stickers in a conversation, in
//! every state their file can be in. A tap always does something: it opens,
//! asks for the file, asks again or stops asking.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::ipc::feature;
use confluence_core::model::*;

use crate::album;
use crate::bubbles::{Action, Context, duration, size_text};
use crate::fit::{Fit, Lies, Mosaic, Size, Wrap};
use crate::i18n::{tr, trf2};
use crate::ring::Ring;
use crate::transfers::{self, Key, View};
use crate::{crossfade, motion, pictures, stage};

/// Longest side a picture is kept at here, enough for screens of twice and
/// more pixels per point.
pub const PICTURE_SIDE: u32 = 960;
/// The same for the frames of one that moves, of which there are many.
const FRAME_SIDE: u32 = 480;
/// Longest side of a sticker, and the square that waits for one.
const STICKER_SIDE: f64 = 130.0;
const STICKER_WAITS: i32 = 120;
/// Style class of what shows one part of an album. Its name is the id of the
/// message.
pub const PART: &str = "album-part";

thread_local! {
    /// The picture each message shows. A bubble that is made again begins with
    /// it, also when its file is another one by now.
    static SHOWN: RefCell<HashMap<Key, glib::WeakRef<gdk::Texture>>> = RefCell::default();
}

/// The mark on the better copy of a picture or a video.
pub fn quality_mark(quality: MediaQuality) -> Option<&'static str> {
    match quality {
        MediaQuality::Hd => Some("HD"),
        MediaQuality::Standard | MediaQuality::Original => None,
    }
}

fn percent_text(view: View) -> Option<String> {
    view.percent().map(|percent| format!("{percent} %"))
}

/// What stands under the button in the middle of a picture or a video.
fn note(view: View, media: &Media) -> String {
    match view {
        View::Here => String::new(),
        View::Waiting | View::Downloading { .. } => percent_text(view).unwrap_or_else(|| tr("Downloading…").to_string()),
        View::NotHere => media.size.filter(|bytes| *bytes > 0).map(size_text).unwrap_or_default(),
        View::Failed => tr("Could not download").to_string(),
        View::Gone => tr("No longer on the server").to_string(),
    }
}

fn tile_icon(view: View) -> &'static str {
    match view {
        View::Here => "media-playback-start-symbolic",
        View::Waiting | View::Downloading { .. } => "media-playback-stop-symbolic",
        View::NotHere => "folder-download-symbolic",
        View::Failed => "view-refresh-symbolic",
        View::Gone => "image-missing-symbolic",
    }
}

fn hint(view: View, here: &'static str) -> &'static str {
    match view {
        View::Here => here,
        View::Waiting | View::Downloading { .. } => tr("Stop"),
        View::NotHere => tr("Download"),
        View::Failed | View::Gone => tr("Try again"),
    }
}

/// The sign on a file that is on its way out: it stops as long as it can be
/// stopped.
pub fn upload_icon(stops: bool, otherwise: &'static str) -> &'static str {
    if stops { "media-playback-stop-symbolic" } else { otherwise }
}

/// Where a picture is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    /// It fills a bubble.
    Alone,
    /// In an album, with others beside it. In a small place there is no room
    /// for words.
    Part { small: bool },
    /// The last one of an album that has a place, over which stands how many
    /// more there are.
    Last(u32),
}

/// A picture, or a video behind its preview.
struct Tile {
    ctx: Rc<Context>,
    key: Key,
    media: Media,
    form: Form,
    /// It is on its way out, and whether its account tells how far it is.
    up: Option<bool>,
    /// The button stops the upload.
    stops: Cell<bool>,
    frame: glib::WeakRef<Fit>,
    picture: gtk::Picture,
    /// The button in the middle and the text under it.
    centre: gtk::Box,
    button: gtk::Button,
    ring: Ring,
    note: gtk::Label,
    view: Cell<View>,
    /// The file that is on show, or on its way to be.
    shown: RefCell<Option<String>>,
    /// It began with the picture of the bubble before it.
    follows: bool,
}

impl Tile {
    fn refresh(self: &Rc<Self>) {
        let view = self.ctx.transfers.view(&self.key, &self.media);
        self.view.set(view);
        let video = self.media.kind == MediaKind::Video;
        let note = match self.up {
            Some(tells) => {
                let (up, stops) = self.ctx.transfers.upload(&self.key, tells);
                self.stops.set(stops);
                self.ring.show(upload_icon(stops, "mail-send-symbolic"), up);
                self.button.set_tooltip_text(stops.then(|| tr("Cancel")));
                // Without anything to stop, a tap is one on the picture.
                self.button.set_can_target(stops);
                percent_text(up).unwrap_or_default()
            }
            None => {
                self.ring.show(tile_icon(view), view);
                let hint = hint(view, tr("Play"));
                let note = note(view, &self.media);
                let untold = self.form == Form::Part { small: true } && matches!(view, View::Failed | View::Gone);
                self.button.set_tooltip_text(Some(&if untold { format!("{note}. {hint}") } else { hint.to_string() }));
                note
            }
        };
        self.note.set_visible(!note.is_empty() && self.form != Form::Part { small: true });
        self.note.set_text(&note);
        // A picture that is here needs nothing over it.
        let bare = !video && view == View::Here && self.up.is_none();
        self.centre.set_visible(!bare && !matches!(self.form, Form::Last(_)));
        if view == View::Here
            && !video
            && let Some(path) = &self.media.path
        {
            self.load(path);
        }
    }

    fn load(self: &Rc<Self>, path: &str) {
        if self.shown.replace(Some(path.to_string())).as_deref() == Some(path) {
            return;
        }
        if let Some(picture) = pictures::kept(path, PICTURE_SIDE) {
            self.set(path, &picture, true);
            return;
        }
        let (weak, path) = (Rc::downgrade(self), path.to_string());
        glib::spawn_future_local(async move {
            let picture = pictures::fitted(&path, PICTURE_SIDE).await;
            let Some(this) = weak.upgrade() else { return };
            match picture {
                // A better copy takes the place of the plain one unseen.
                Some(picture) => this.set(&path, &picture, this.follows),
                // Then it is a file like any other.
                None => (this.ctx.on_action)(Action::Unreadable(this.key.2.clone())),
            }
        });
    }

    fn set(&self, path: &str, picture: &pictures::Fitted, at_once: bool) {
        if at_once {
            self.picture.set_paintable(Some(&picture.texture));
        } else {
            crossfade::show(&self.picture, None, &picture.texture);
        }
        SHOWN.with_borrow_mut(|shown| {
            shown.retain(|_, texture| texture.upgrade().is_some());
            shown.insert(self.key.clone(), picture.texture.downgrade());
        });
        if let Some(frame) = self.frame.upgrade() {
            frame.set_size(Size::Picture { width: picture.width, height: picture.height });
        }
        if pictures::is_animated(path) {
            stage::animate_at(&self.picture, path, stage::Role::Listed, FRAME_SIDE);
            if let Some(over) = self.picture.parent().and_downcast::<gtk::Overlay>() {
                add_play_mark(&over, &self.picture);
            }
        }
    }

    /// The button in the middle.
    fn pressed(&self) {
        if self.stops.get() { self.ctx.transfers.cancel(self.key.clone()) } else { self.tapped() }
    }

    fn tapped(&self) {
        if matches!(self.form, Form::Last(_)) {
            // The rest of the album is behind it, whether this one is here or
            // not.
            (self.ctx.on_action)(Action::Look(self.key.2.clone()));
        } else if self.view.get().is_coming() {
            self.ctx.transfers.cancel(self.key.clone());
        } else if self.view.get() != View::Here || !stage::tapped(&self.picture) {
            (self.ctx.on_action)(Action::Open(self.key.2.clone()));
        }
    }
}

/// Shows over a picture that a tap would play it.
fn add_play_mark(over: &gtk::Overlay, picture: &gtk::Picture) {
    let mark = gtk::Image::from_icon_name("media-playback-start-symbolic");
    mark.add_css_class("play-mark");
    mark.set_halign(gtk::Align::End);
    mark.set_valign(gtk::Align::End);
    // A tap on it is one on the picture.
    mark.set_can_target(false);
    stage::mark(picture, &mark);
    over.add_overlay(&mark);
}

/// Lays the time and the marks of a message on its pictures.
fn lay_stamp(over: &gtk::Overlay, stamp: &gtk::Widget) {
    stamp.add_css_class("media-pill");
    stamp.set_halign(gtk::Align::End);
    stamp.set_valign(gtk::Align::End);
    stamp.set_can_target(false);
    over.add_overlay(stamp);
}

/// Builds the place of a picture or a video. `stamp`, its time and marks,
/// lies on it when there is no text under it to go with.
pub fn picture(ctx: &Rc<Context>, m: &Message, media: &Media, stamp: Option<&gtk::Widget>) -> gtk::Widget {
    let (over, tile) = tile(ctx, m, media, Form::Alone);
    if let Some(stamp) = stamp {
        lay_stamp(&over, stamp);
    }
    let size = Size::Picture { width: media.width.unwrap_or(0), height: media.height.unwrap_or(0) };
    let frame = Fit::new(&over, size);
    tile.frame.set(Some(&frame));
    tile.refresh();
    frame.upcast()
}

/// Marks what shows one part of an album.
pub fn as_part(widget: gtk::Widget, m: &Message) -> gtk::Widget {
    widget.set_widget_name(&m.id);
    widget.add_css_class(PART);
    widget
}

/// Builds the pictures and videos of an album, more than one, each in its own
/// state. `stamp` lies on them as on a single one.
pub fn pictures(ctx: &Rc<Context>, parts: &[(&Message, &Media)], stamp: Option<&gtk::Widget>) -> gtk::Widget {
    let mosaic = Mosaic::new(parts.len());
    // Any width tells which of them go three in a line.
    let width = 300;
    let cells = album::layout(parts.len(), width, width);
    let lowest = cells.last().map(|cell| cell.y).filter(|_| stamp.is_some());
    for ((m, media), cell) in parts.iter().zip(cells) {
        let form = match cell.more {
            Some(more) => Form::Last(more),
            None => Form::Part { small: cell.w * 3 < width },
        };
        let (over, tile) = tile(ctx, m, media, form);
        if form == (Form::Part { small: true }) && lowest == Some(cell.y) {
            // The time lies on these, or on the last of them.
            tile.centre.add_css_class("over-stamp");
        }
        mosaic.append(&as_part(over.upcast(), m));
        tile.refresh();
    }
    let over = gtk::Overlay::new();
    over.set_child(Some(&mosaic));
    over.add_css_class("media-album");
    over.set_overflow(gtk::Overflow::Hidden);
    if let Some(stamp) = stamp {
        lay_stamp(&over, stamp);
    }
    over.upcast()
}

/// Builds a picture or a video for its place in a bubble or in an album. It
/// shows nothing before its first `refresh`.
fn tile(ctx: &Rc<Context>, m: &Message, media: &Media, form: Form) -> (gtk::Overlay, Rc<Tile>) {
    let video = media.kind == MediaKind::Video;
    let key = transfers::key_of(m);
    let picture = gtk::Picture::new();
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk::ContentFit::Cover);
    // The picture that was here a moment ago stays until its better copy is
    // read; otherwise the small preview the network sent stands in until the
    // file is here.
    let here = !video && ctx.transfers.view(&key, media) == View::Here;
    let before = SHOWN.with_borrow(|shown| shown.get(&key).and_then(|texture| texture.upgrade())).filter(|_| here);
    let follows = before.is_some();
    if let Some(preview) = before.or_else(|| media.thumbnail.as_deref().and_then(pictures::load)) {
        picture.set_paintable(Some(&preview));
    }
    let over = gtk::Overlay::new();
    over.set_child(Some(&picture));
    over.add_css_class("media-tile");
    over.set_overflow(gtk::Overflow::Hidden);

    let small = form == Form::Part { small: true };
    let ring = match (small, video) {
        (true, _) => Ring::new(32, 16),
        (false, true) => Ring::new(52, 20),
        (false, false) => Ring::new(44, 20),
    };
    let button = gtk::Button::new();
    button.set_child(Some(&ring.root));
    button.add_css_class("circular");
    button.add_css_class("media-button");
    if small {
        button.add_css_class("small");
    }
    button.set_halign(gtk::Align::Center);
    let text = gtk::Label::new(None);
    text.add_css_class("media-note");
    text.add_css_class("caption");
    text.set_ellipsize(pango::EllipsizeMode::End);
    text.set_halign(gtk::Align::Center);
    text.set_can_target(false);
    let centre = gtk::Box::new(gtk::Orientation::Vertical, 6);
    centre.set_halign(gtk::Align::Center);
    centre.set_valign(gtk::Align::Center);
    centre.append(&button);
    centre.append(&text);
    over.add_overlay(&centre);

    if let Form::Last(more) = form {
        let count = gtk::Label::new(Some(&format!("+{more}")));
        count.add_css_class("album-more");
        count.set_can_target(false);
        over.add_overlay(&count);
    }

    // What it is, in the corner at the top left. In an album the button is
    // right under it.
    let corner = Wrap::new(4, if form == Form::Alone { Lies::AtStart } else { Lies::InOneLine });
    corner.add_css_class("media-corner");
    corner.set_halign(gtk::Align::Start);
    corner.set_valign(gtk::Align::Start);
    corner.set_can_target(false);
    if let Some(mark) = quality_mark(media.quality) {
        let mark = gtk::Label::new(Some(mark));
        mark.add_css_class("media-mark");
        corner.append(&mark);
    }
    if let Some(length) = media.duration_ms.filter(|ms| video && *ms > 0) {
        // In a small place there is room for no more than that.
        let text = if small { duration(length) } else { format!("▶ {}", duration(length)) };
        let pill = gtk::Label::new(Some(&text));
        pill.add_css_class("media-pill");
        pill.add_css_class("caption");
        pill.add_css_class("numeric");
        corner.append(&pill);
    }
    if corner.first_child().is_some() {
        over.add_overlay(&corner);
    }

    let tile = Rc::new(Tile {
        ctx: ctx.clone(),
        key,
        media: media.clone(),
        form,
        up: ctx.going_up(m),
        stops: Cell::new(false),
        frame: glib::WeakRef::new(),
        picture,
        centre,
        button,
        ring,
        note: text,
        view: Cell::new(View::NotHere),
        shown: RefCell::new(None),
        follows,
    });
    let weak = Rc::downgrade(&tile);
    tile.button.connect_clicked(move |_| {
        if let Some(tile) = weak.upgrade() {
            tile.pressed();
        }
    });
    let click = gtk::GestureClick::new();
    let weak = Rc::downgrade(&tile);
    click.connect_released(move |_, _, _, _| {
        if let Some(tile) = weak.upgrade() {
            tile.tapped();
        }
    });
    // On all of it: what lies around the button is not the picture's.
    over.add_controller(click);
    let weak = Rc::downgrade(&tile);
    ctx.transfers.listen(tile.key.clone(), &over, move |_| {
        if let Some(tile) = weak.upgrade() {
            tile.refresh();
        }
    });
    // It keeps what works it; nothing in there holds it.
    let works = tile.clone();
    over.connect_map(move |_| works.refresh());
    (over, tile)
}

/// The icon for a kind of file.
pub fn file_icon(mime: &str) -> &'static str {
    let has = |words: &[&str]| words.iter().any(|word| mime.contains(word));
    match mime.split('/').next().unwrap_or_default() {
        "image" => "image-x-generic-symbolic",
        "audio" => "audio-x-generic-symbolic",
        "video" => "video-x-generic-symbolic",
        _ if has(&["pdf", "msword", "officedocument", "opendocument", "ms-excel", "ms-powerpoint", "rtf", "epub"]) => {
            "x-office-document-symbolic"
        }
        _ if has(&["zip", "tar", "compress", "7z", "rar", "bzip", "package", "archive", "x-deb", "x-rpm", "iso9660", "disk"]) => {
            "package-x-generic-symbolic"
        }
        "text" => "text-x-generic-symbolic",
        _ if has(&["json", "xml", "yaml", "script", "sql"]) => "text-x-generic-symbolic",
        _ => "x-office-document-symbolic",
    }
}

/// What kind of file it is in a few letters: its extension, or else what its
/// type says.
fn type_name(name: Option<&str>, mime: &str) -> String {
    let extension = name.and_then(|name| Path::new(name).extension()).and_then(|e| e.to_str());
    let short = |e: &&str| !e.is_empty() && e.len() <= 6 && e.bytes().all(|b| b.is_ascii_alphanumeric());
    if let Some(extension) = extension.filter(short) {
        return extension.to_uppercase();
    }
    let subtype = mime.split(';').next().unwrap_or_default().split('/').nth(1).unwrap_or_default();
    let subtype = subtype.strip_prefix("x-").unwrap_or(subtype);
    if subtype.is_empty() || subtype == "octet-stream" { String::new() } else { subtype.to_uppercase() }
}

/// The line under the name of a file.
fn file_line(view: View, media: &Media) -> String {
    let size = media.size.filter(|bytes| *bytes > 0);
    match view {
        View::Failed => tr("Could not download").to_string(),
        View::Gone => tr("No longer on the server").to_string(),
        View::Waiting | View::Downloading { .. } => {
            let total = if let View::Downloading { total, .. } = view { total.or(size) } else { None };
            match (percent_text(view), total) {
                (Some(percent), Some(total)) => trf2("{} of {}", &percent, &size_text(total)),
                _ => tr("Downloading…").to_string(),
            }
        }
        View::Here | View::NotHere => {
            let kind = Some(type_name(media.file_name.as_deref(), &media.mime)).filter(|kind| !kind.is_empty());
            [kind, size.map(size_text)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        }
    }
}

fn file_tile_icon(view: View, mime: &str) -> &'static str {
    match view {
        View::Here => file_icon(mime),
        View::Gone => "dialog-warning-symbolic",
        other => tile_icon(other),
    }
}

/// Builds the row of a file: what it is, its name and its size. `fallback`
/// is its name when it has none. `stamp`, its time and marks, goes at the end
/// of the last line when there is no text under it to go with.
pub fn file(ctx: &Rc<Context>, m: &Message, media: &Media, fallback: &str, stamp: Option<&gtk::Widget>) -> gtk::Widget {
    let ring = Ring::new(44, 22);
    ring.root.add_css_class("file-tile");
    let name = gtk::Label::new(Some(media.file_name.as_deref().filter(|name| !name.is_empty()).unwrap_or(fallback)));
    name.set_xalign(0.0);
    name.set_wrap(true);
    name.set_wrap_mode(pango::WrapMode::WordChar);
    name.set_lines(2);
    // The end of a name says what the file is.
    name.set_ellipsize(pango::EllipsizeMode::Middle);
    name.set_max_width_chars(26);
    name.add_css_class("heading");
    let line = gtk::Label::new(None);
    line.set_xalign(0.0);
    line.set_ellipsize(pango::EllipsizeMode::End);
    line.add_css_class("caption");
    line.add_css_class("numeric");
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    // The time goes in another line where both do not fit.
    let under = Wrap::new(8, if stamp.is_some() { Lies::Apart } else { Lies::AtStart });
    under.append(&line);
    if let Some(stamp) = stamp {
        under.append(stamp);
    }
    text.append(&name);
    text.append(&under);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&ring.root);
    content.append(&text);
    let row = gtk::Button::new();
    row.set_child(Some(&content));
    row.add_css_class("flat");
    row.add_css_class("file-row");

    let (key, media) = (transfers::key_of(m), media.clone());
    let refresh = {
        let (transfers, key, weak, up) = (ctx.transfers.clone(), key.clone(), row.downgrade(), ctx.going_up(m));
        // What the row shows, and whether a tap on it stops what comes or
        // goes.
        move || {
            if let Some(tells) = up {
                let (view, stops) = transfers.upload(&key, tells);
                ring.show(upload_icon(stops, file_icon(&media.mime)), view);
                line.set_text(&if stops { file_line(view, &media) } else { tr("Sending").to_string() });
                if let Some(row) = weak.upgrade() {
                    row.set_tooltip_text(Some(tr(if stops { "Cancel" } else { "Open with another application" })));
                }
                return stops;
            }
            let view = transfers.view(&key, &media);
            ring.show(file_tile_icon(view, &media.mime), view);
            line.set_text(&file_line(view, &media));
            if let Some(row) = weak.upgrade() {
                row.set_tooltip_text(Some(hint(view, tr("Open with another application"))));
            }
            view.is_coming()
        }
    };
    let refresh = Rc::new(refresh);
    refresh();
    let weak = Rc::downgrade(&refresh);
    ctx.transfers.listen(key.clone(), &row, move |_| {
        if let Some(refresh) = weak.upgrade() {
            refresh();
        }
    });
    let (transfers, on_action) = (ctx.transfers.clone(), ctx.on_action.clone());
    row.connect_clicked(move |_| {
        if refresh() {
            transfers.cancel(key.clone());
        } else {
            on_action(Action::Open(key.2.clone()));
        }
    });
    row.upcast()
}

/// A sticker that is here, at its own size. `came`: it takes the place of what
/// stood in for it, `preview` or nothing.
fn sticker_here(ctx: &Context, id: &str, path: &str, came: bool, preview: Option<&str>) -> Option<gtk::Widget> {
    let texture = pictures::load(path)?;
    let picture = gtk::Picture::for_paintable(&texture);
    if came {
        picture.set_paintable(gdk::Paintable::NONE);
        crossfade::show(&picture, preview.and_then(pictures::load).map(|preview| preview.upcast()), &texture);
    }
    picture.set_can_shrink(true);
    let framed = sticker_frame(&picture, texture.width() as f64, texture.height() as f64);
    let click = gtk::GestureClick::new();
    let (on_action, id) = (ctx.on_action.clone(), id.to_string());
    click.connect_released(move |g, _, _, _| {
        if g.widget().and_downcast::<gtk::Picture>().is_some_and(|picture| !stage::tapped(&picture)) {
            on_action(Action::Open(id.clone()));
        }
    });
    picture.add_controller(click);
    if pictures::is_animated(path) {
        stage::animate(&picture, path, stage::Role::Listed);
        add_play_mark(&framed, &picture);
    }
    Some(framed.upcast())
}

/// A picture asks for the size of its image, and the frames of a sticker are
/// smaller than its file. Laid over a box of a fixed size it takes that size,
/// whatever it shows and however much room there is.
fn sticker_frame(picture: &gtk::Picture, width: f64, height: f64) -> gtk::Overlay {
    let scale = (STICKER_SIDE / width.max(1.0)).min(STICKER_SIDE / height.max(1.0)).min(1.0);
    picture.add_css_class("bubble-picture");
    picture.set_overflow(gtk::Overflow::Hidden);
    let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
    area.set_size_request((width * scale) as i32, (height * scale) as i32);
    let framed = gtk::Overlay::new();
    framed.set_child(Some(&area));
    framed.add_overlay(picture);
    framed.set_halign(gtk::Align::Start);
    framed
}

/// Its preview, or an empty square, while it is on its way. The daemon
/// fetches every sticker, so there is nothing to press but to try again; only
/// one of an older daemon waits to be asked for.
fn sticker_waits(ctx: &Context, id: &str, media: &Media, view: View) -> gtk::Widget {
    let preview = media.thumbnail.as_deref().and_then(pictures::load);
    let framed = match &preview {
        Some(preview) => {
            let picture = gtk::Picture::for_paintable(preview);
            let (width, height) = (preview.width() as f64, preview.height() as f64);
            // A preview is small: it takes the place of what is to come.
            let grown = STICKER_SIDE / width.max(height).max(1.0);
            sticker_frame(&picture, width * grown.max(1.0), height * grown.max(1.0))
        }
        None => {
            let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
            area.set_size_request(STICKER_WAITS, STICKER_WAITS);
            let framed = gtk::Overlay::new();
            framed.set_child(Some(&area));
            framed.set_halign(gtk::Align::Start);
            framed
        }
    };
    let asks = match view {
        View::Failed | View::Gone => true,
        View::NotHere => !ctx.client.has(feature::TRANSFERS),
        _ => false,
    };
    let over: gtk::Widget = if asks {
        let button = gtk::Button::from_icon_name(tile_icon(view));
        button.add_css_class("circular");
        button.add_css_class("media-button");
        button.set_size_request(44, 44);
        let hint = match view {
            View::NotHere => tr("Download").to_string(),
            _ => format!("{}. {}", note(view, media), tr("Try again")),
        };
        button.set_tooltip_text(Some(&hint));
        let (on_action, id) = (ctx.on_action.clone(), id.to_string());
        button.connect_clicked(move |_| on_action(Action::Open(id.clone())));
        button.upcast()
    } else {
        on_its_way(&framed, preview.is_some()).upcast()
    };
    over.set_halign(gtk::Align::Center);
    over.set_valign(gtk::Align::Center);
    framed.add_overlay(&over);
    framed.upcast()
}

/// The sign that a sticker comes. Over a preview, which may have any color, it
/// has a ground of its own, and says it in words only where there is room for
/// them.
fn on_its_way(framed: &gtk::Overlay, on_preview: bool) -> gtk::Box {
    let words = tr("Downloading…");
    let busy = motion::busy_with(24, words, gtk::Orientation::Vertical);
    busy.add_css_class("caption");
    busy.set_can_target(false);
    framed.set_tooltip_text(Some(words));
    if on_preview {
        busy.add_css_class("media-note");
        let around = framed.downgrade();
        // Only there the letters have the size they are drawn with.
        busy.connect_map(move |busy| {
            let (Some(around), Some(words)) = (around.upgrade(), busy.last_child()) else { return };
            words.set_visible(true);
            let fits = |way| busy.measure(way, -1).1 <= around.measure(way, -1).0;
            words.set_visible(fits(gtk::Orientation::Horizontal) && fits(gtk::Orientation::Vertical));
        });
    }
    busy
}

/// Builds a sticker, or what stands in for it. `None` when its file is here
/// and cannot be drawn.
pub fn sticker(ctx: &Rc<Context>, m: &Message, media: &Media) -> Option<gtk::Widget> {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let key = transfers::key_of(m);
    let shown = Rc::new(Cell::new(ctx.transfers.view(&key, media)));
    let make = {
        let (ctx, id, media) = (ctx.clone(), m.id.clone(), media.clone());
        move |view, came| match media.path.as_deref().filter(|_| view == View::Here) {
            Some(path) => sticker_here(&ctx, &id, path, came, media.thumbnail.as_deref()),
            None => Some(sticker_waits(&ctx, &id, &media, view)),
        }
    };
    holder.append(&make(shown.get(), false)?);
    let (transfers, media, of) = (ctx.transfers.clone(), media.clone(), key.clone());
    ctx.transfers.listen(key, &holder, move |holder| {
        let view = transfers.view(&of, &media);
        // How far it is does not show; that it waits does.
        let same = |a: View, b: View| a == b || a.is_coming() && b.is_coming();
        if !same(shown.replace(view), view)
            && let Some(new) = make(view, true)
        {
            while let Some(old) = holder.first_child() {
                holder.remove(&old);
            }
            holder.append(&new);
        }
    });
    Some(holder.upcast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_tile_icon_by_mime() {
        for (mime, icon) in [
            ("application/pdf", "x-office-document-symbolic"),
            ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", "x-office-document-symbolic"),
            ("application/vnd.oasis.opendocument.text", "x-office-document-symbolic"),
            ("text/plain", "text-x-generic-symbolic"),
            ("application/json", "text-x-generic-symbolic"),
            ("application/zip", "package-x-generic-symbolic"),
            ("application/vnd.android.package-archive", "package-x-generic-symbolic"),
            ("application/x-tar", "package-x-generic-symbolic"),
            ("audio/mpeg", "audio-x-generic-symbolic"),
            ("video/webm", "video-x-generic-symbolic"),
            ("image/heic", "image-x-generic-symbolic"),
            ("", "x-office-document-symbolic"),
        ] {
            assert_eq!(file_tile_icon(View::Here, mime), icon, "{mime}");
        }
        assert_eq!(file_tile_icon(View::NotHere, "application/pdf"), "folder-download-symbolic");
        assert_eq!(file_tile_icon(View::Waiting, "application/pdf"), "media-playback-stop-symbolic");
        assert_eq!(file_tile_icon(View::Failed, "application/pdf"), "view-refresh-symbolic");
        assert_eq!(file_tile_icon(View::Gone, "application/pdf"), "dialog-warning-symbolic");
    }

    #[test]
    fn only_the_better_copy_has_a_mark() {
        assert_eq!(quality_mark(MediaQuality::Hd), Some("HD"));
        assert_eq!(quality_mark(MediaQuality::Standard), None);
        assert_eq!(quality_mark(MediaQuality::Original), None);
    }

    #[test]
    fn a_file_says_what_it_is_in_a_few_letters() {
        assert_eq!(type_name(Some("Report.pdf"), "application/pdf"), "PDF");
        assert_eq!(type_name(Some("KernelDSP-1.19.0-Experimental.apk"), ""), "APK");
        assert_eq!(type_name(Some("archive.tar.gz"), ""), "GZ");
        // No extension, or something that is none.
        assert_eq!(type_name(Some("README"), "text/plain; charset=utf-8"), "PLAIN");
        assert_eq!(type_name(Some("Dr. Smith"), "application/x-tar"), "TAR");
        assert_eq!(type_name(None, "application/octet-stream"), "");
        assert_eq!(type_name(None, ""), "");
    }

    #[test]
    fn the_line_of_a_file_for_each_state() {
        let media = Media {
            kind: MediaKind::File,
            mime: "application/pdf".into(),
            file_name: Some("Report.pdf".into()),
            size: Some(12_000_000),
            ..Default::default()
        };
        assert_eq!(file_line(View::Here, &media), "PDF · 12 MB");
        assert_eq!(file_line(View::NotHere, &media), "PDF · 12 MB");
        assert_eq!(file_line(View::Waiting, &media), tr("Downloading…"));
        let half = View::Downloading { done: 5_400_000, total: Some(12_000_000) };
        assert_eq!(file_line(half, &media), trf2("{} of {}", "45 %", "12 MB"));
        assert_eq!(file_line(View::Downloading { done: 1, total: None }, &media), tr("Downloading…"));
        assert_eq!(file_line(View::Failed, &media), tr("Could not download"));
        assert_eq!(file_line(View::Gone, &media), tr("No longer on the server"));
        assert_eq!(file_line(View::Here, &Media::default()), "");
    }

    #[test]
    fn a_tile_says_how_large_or_how_far() {
        let media = Media { size: Some(300_000), ..Default::default() };
        assert_eq!(note(View::NotHere, &media), "300 kB");
        assert_eq!(note(View::Downloading { done: 1, total: Some(3) }, &media), "33 %");
        assert_eq!(note(View::Waiting, &media), tr("Downloading…"));
        assert_eq!(note(View::Here, &media), "");
        assert_eq!(note(View::Gone, &media), tr("No longer on the server"));
    }
}
