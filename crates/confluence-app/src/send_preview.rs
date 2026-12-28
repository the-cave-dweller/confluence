//! A look at files before they are sent: what they are, words to go with
//! them, and in which form they leave. Nothing in here is lost when the
//! service does not take it: the dialog keeps what is left.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use anyhow::{Context as _, Result, anyhow};
use gtk::{gdk, gio, glib};
use confluence_core::ipc::{ChosenFile, FileSelection};
use confluence_core::model::*;
use confluence_core::paths;

use crate::audio;
use crate::bubbles::size_text;
use crate::i18n::{known, tr, trn};
use crate::{media_tile, pictures};

/// Longest side a picture is kept at here, and its height at most.
const PICTURE_SIDE: u32 = 960;
const PICTURE_HEIGHT: i32 = 260;
/// Side of the small one in a list of several.
const SMALL: i32 = 48;
/// Keep the list sharp even at triple scale without retaining full previews.
const TILE_SIDE: u32 = SMALL as u32 * 3;

/// What is to be sent.
#[derive(Clone)]
enum Source {
    File(PathBuf),
    /// From the clipboard: it is a file only once it is sent.
    Picture(gdk::Texture),
}

#[derive(Clone)]
pub struct Item {
    source: Source,
    kind: MediaKind,
    mime: Option<String>,
    size: Option<u64>,
    /// It is what every network takes for a voice message already.
    voice: bool,
}

/// Whether the beginning of a file is that of a sound of one channel in
/// Ogg/Opus, which needs no conversion to be a voice message.
fn is_voice(head: &[u8]) -> bool {
    // The first page has the header of the codec alone: after the table of
    // its segments, a mark, a version and the channels.
    let Some(segments) = head.get(26).filter(|_| head.starts_with(b"OggS")) else { return false };
    let codec = 27 + *segments as usize;
    head.get(codec..codec + 8) == Some(b"OpusHead") && head.get(codec + 9) == Some(&1)
}

fn kind_of(mime: Option<&str>) -> MediaKind {
    match mime.and_then(|mime| mime.split('/').next()) {
        Some("image") => MediaKind::Image,
        Some("video") => MediaKind::Video,
        Some("audio") => MediaKind::Audio,
        _ => MediaKind::File,
    }
}

impl Item {
    /// Nothing for what is not a file that can be read, a folder first of
    /// all.
    pub fn of_file(path: &Path) -> Option<Item> {
        let about = std::fs::metadata(path).ok().filter(|about| about.is_file())?;
        let (content_type, _) = gio::content_type_guess(Some(path), None::<&[u8]>);
        let mime = gio::content_type_get_mime_type(&content_type).map(|mime| mime.to_string());
        let kind = kind_of(mime.as_deref());
        let voice = kind == MediaKind::Audio && {
            use std::io::Read;
            let mut head = Vec::new();
            let read = std::fs::File::open(path).and_then(|file| file.take(512).read_to_end(&mut head));
            read.is_ok() && is_voice(&head)
        };
        Some(Item { source: Source::File(path.to_path_buf()), kind, mime, size: Some(about.len()), voice })
    }

    pub fn of_picture(texture: gdk::Texture) -> Item {
        let mime = Some("image/png".to_string());
        Item { source: Source::Picture(texture), kind: MediaKind::Image, mime, size: None, voice: false }
    }

    fn name(&self) -> String {
        match &self.source {
            Source::File(path) => path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            Source::Picture(_) => tr("Photo").to_string(),
        }
    }

    fn looks(&self) -> bool {
        matches!(self.kind, MediaKind::Image | MediaKind::Video)
    }
}

/// In which form files leave, as the switches say.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Form {
    /// Pictures and videos as they are, as files.
    as_file: bool,
    /// Sounds as voice messages.
    as_voice: bool,
}

fn leaves_as(kind: MediaKind, form: Form) -> MediaKind {
    match kind {
        MediaKind::Image | MediaKind::Video if form.as_file => MediaKind::File,
        MediaKind::Audio if form.as_voice => MediaKind::Voice,
        other => other,
    }
}

/// Whether the sounds among these can leave as voice messages. `converts`:
/// the service has a program that makes them so.
fn can_be_voice(items: &[Item], converts: bool) -> bool {
    items.iter().filter(|item| item.kind == MediaKind::Audio).all(|item| converts || item.voice)
}

/// The next thing to send.
#[derive(Clone, PartialEq, Debug)]
pub enum Step {
    Text(String),
    Media(Box<OutgoingMedia>),
    Files(FileSelection),
}

/// Compatibility with an older service that only accepts one file. Not
/// every network carries words with a sound, so there they go before it.
fn step(kind: MediaKind, path: &Path, mime: Option<String>, words: &str, form: Form) -> Step {
    let kind = leaves_as(kind, form);
    let words = words.trim();
    if matches!(kind, MediaKind::Audio | MediaKind::Voice) && !words.is_empty() {
        return Step::Text(words.to_string());
    }
    Step::Media(Box::new(OutgoingMedia {
        kind,
        path: path.to_string_lossy().into_owned(),
        mime,
        caption: Some(words.to_string()).filter(|words| !words.is_empty()),
        ..Default::default()
    }))
}

/// Writes a picture where the recordings are too: the service deletes what is
/// in there with its message, and with its account.
fn write(texture: &gdk::Texture, account: &str) -> Result<PathBuf> {
    let dir = audio::outgoing_dir(&paths::cache_dir(), account)?;
    let stamp = glib::DateTime::now_local().and_then(|d| d.format("%Y%m%d-%H%M%S")).map(|s| s.to_string());
    let path = dir.join(format!("picture-{}-{}.png", stamp.unwrap_or_default(), glib::monotonic_time() % 1_000_000));
    texture.save_to_png(&path).context("writing the picture")?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(path)
}

/// Hands one thing over to the service, which takes it or says why not.
pub type Send = Rc<dyn Fn(Step) -> Pin<Box<dyn Future<Output = Result<()>>>>>;

pub struct Preview {
    dialog: adw::Dialog,
    parent: gtk::Widget,
    /// What is shown of the files.
    files: gtk::Box,
    title: adw::WindowTitle,
    as_file: adw::SwitchRow,
    as_voice: adw::SwitchRow,
    forms: adw::PreferencesGroup,
    words: gtk::Entry,
    error: gtk::Label,
    items: RefCell<Vec<Item>>,
    account: String,
    send: Send,
    selection_id: Option<String>,
    sending: Cell<bool>,
    /// The service has a program that converts sounds.
    converts: Cell<bool>,
    /// Itself, while the dialog is there or something is being sent.
    held: RefCell<Option<Rc<Preview>>>,
    me: Weak<Preview>,
}

/// Shows `items`, which are to go to a conversation called `name`, over
/// `parent`. `as_files` is whether pictures are taken for files at first.
pub fn show(
    parent: &impl IsA<gtk::Widget>,
    destination: (&str, &str),
    send_files: bool,
    items: Vec<Item>,
    as_files: bool,
    send: Send,
) -> Rc<Preview> {
    let (account, name) = destination;
    let title = adw::WindowTitle::new(name, "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    let files = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let as_file = adw::SwitchRow::new();
    as_file.set_title(tr("Send as a file"));
    as_file.set_active(as_files);
    let as_voice = adw::SwitchRow::new();
    as_voice.set_title(tr("Send as a voice message"));
    let forms = adw::PreferencesGroup::new();
    forms.add(&as_file);
    forms.add(&as_voice);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 12);
    column.set_margin_top(6);
    column.set_margin_bottom(6);
    column.set_margin_start(12);
    column.set_margin_end(12);
    column.append(&files);
    column.append(&forms);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_propagate_natural_height(true);
    scroll.set_child(Some(&column));
    let words = gtk::Entry::new();
    words.set_placeholder_text(Some(tr("Add a caption…")));
    words.set_hexpand(true);
    let go = gtk::Button::from_icon_name("confluence-send-symbolic");
    go.set_tooltip_text(Some(tr("Send")));
    go.add_css_class("circular");
    go.add_css_class("suggested-action");
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bottom.add_css_class("preview-bottom");
    bottom.append(&words);
    bottom.append(&go);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scroll));
    let error = gtk::Label::new(None);
    error.set_wrap(true);
    error.set_xalign(0.0);
    error.set_margin_start(16);
    error.set_margin_end(16);
    error.set_visible(false);
    error.add_css_class("error");
    view.add_bottom_bar(&error);
    view.add_bottom_bar(&bottom);
    let dialog = adw::Dialog::new();
    dialog.set_title(name);
    dialog.set_content_width(440);
    dialog.set_child(Some(&view));
    dialog.set_default_widget(Some(&go));
    words.set_activates_default(true);

    let this = Rc::new_cyclic(|me| Preview {
        dialog,
        parent: parent.clone().upcast(),
        files,
        title,
        as_file,
        as_voice,
        forms,
        words,
        error,
        items: RefCell::new(items),
        account: account.to_string(),
        send,
        selection_id: send_files.then(|| format!("local-{}", glib::uuid_string_random())),
        sending: Cell::new(false),
        converts: Cell::new(false),
        held: RefCell::new(None),
        me: me.clone(),
    });
    let weak = this.me.clone();
    go.connect_clicked(move |_| {
        if let Some(this) = weak.upgrade() {
            this.go();
        }
    });
    let weak = this.me.clone();
    this.dialog.connect_closed(move |_| {
        if let Some(this) = weak.upgrade() {
            this.held.borrow_mut().take();
        }
    });
    this.dress();
    this.present();
    this
}

impl Preview {
    fn present(self: &Rc<Self>) {
        *self.held.borrow_mut() = Some(self.clone());
        self.dialog.present(Some(&self.parent));
        self.words.grab_focus();
    }

    /// Whether the service can convert sounds, once it is known.
    pub fn set_converts(&self, converts: bool) {
        self.converts.set(converts);
        self.dress_forms();
    }

    pub fn has_sounds(&self) -> bool {
        self.items.borrow().iter().any(|item| item.kind == MediaKind::Audio)
    }

    fn form(&self) -> Form {
        Form { as_file: self.as_file.is_active(), as_voice: self.as_voice.is_active() && self.as_voice.is_sensitive() }
    }

    /// Offers the forms that these files have.
    fn dress_forms(&self) {
        let items = self.items.borrow();
        let looks = items.iter().any(Item::looks);
        let sounds = items.iter().any(|item| item.kind == MediaKind::Audio);
        self.as_file.set_visible(looks);
        self.as_voice.set_visible(sounds);
        self.forms.set_visible(looks || sounds);
        let voice = can_be_voice(&items, self.converts.get());
        self.as_voice.set_sensitive(voice);
        self.as_voice.set_subtitle(if voice { "" } else { tr("Needs ffmpeg or gstreamer1.0-tools") });
    }

    /// Shows the files that are left: a single picture large, several files
    /// in a list.
    fn dress(&self) {
        while let Some(old) = self.files.first_child() {
            self.files.remove(&old);
        }
        let items = self.items.borrow();
        let mut pictures = Vec::new();
        self.title.set_subtitle(&if items.len() > 1 { trn("1 file", "{} files", items.len()) } else { String::new() });
        match items.as_slice() {
            [one] if one.kind == MediaKind::Image => {
                let picture = picture_of(one, PICTURE_SIDE, &mut pictures);
                picture.set_content_fit(gtk::ContentFit::Contain);
                picture.set_size_request(-1, PICTURE_HEIGHT);
                self.files.append(&picture);
            }
            several => {
                let list = gtk::ListBox::new();
                list.set_selection_mode(gtk::SelectionMode::None);
                list.add_css_class("boxed-list");
                for (at, item) in several.iter().enumerate() {
                    list.append(&self.card(at, item, several.len() > 1, &mut pictures));
                }
                self.files.append(&list);
            }
        }
        self.dress_forms();
        // A decoder may hold several full-size buffers. Do not start a
        // decoder per row or keep working for a list that has disappeared.
        if !pictures.is_empty() {
            glib::spawn_future_local(async move {
                for (weak, path, side) in pictures {
                    if weak.upgrade().is_none() {
                        continue;
                    }
                    let fitted = pictures::fitted(&path, side).await;
                    if let (Some(picture), Some(fitted)) = (weak.upgrade(), fitted) {
                        picture.set_paintable(Some(&fitted.texture));
                    }
                }
            });
        }
    }

    /// One file of the list.
    fn card(&self, at: usize, item: &Item, removable: bool, pictures: &mut Vec<PendingPicture>) -> gtk::Box {
        let face: gtk::Widget = if item.kind == MediaKind::Image {
            let picture = picture_of(item, TILE_SIDE, pictures);
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_overflow(gtk::Overflow::Hidden);
            picture.add_css_class("bubble-picture");
            let size = crate::fit::Size::Line { least: SMALL, most: SMALL, height: SMALL };
            crate::fit::Fit::new(&picture, size).upcast()
        } else {
            let icon = gtk::Image::from_icon_name(media_tile::file_icon(item.mime.as_deref().unwrap_or_default()));
            icon.set_pixel_size(24);
            icon.set_size_request(SMALL, SMALL);
            icon.add_css_class("file-tile");
            icon.add_css_class("preview-tile");
            icon.upcast()
        };
        face.set_valign(gtk::Align::Center);
        let name = gtk::Label::new(Some(&item.name()));
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.add_css_class("heading");
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        text.append(&name);
        if let Some(size) = item.size {
            let size = gtk::Label::new(Some(&size_text(size)));
            size.set_xalign(0.0);
            size.add_css_class("caption");
            size.add_css_class("dim-label");
            text.append(&size);
        }
        let card = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        card.set_margin_top(8);
        card.set_margin_bottom(8);
        card.set_margin_start(8);
        card.set_margin_end(8);
        card.append(&face);
        card.append(&text);
        if removable {
            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.set_tooltip_text(Some(tr("Remove")));
            remove.set_valign(gtk::Align::Center);
            remove.add_css_class("flat");
            let weak = self.me.clone();
            remove.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.items.borrow_mut().remove(at);
                    this.dress();
                }
            });
            card.append(&remove);
        }
        card
    }

    /// Keep the dialog alive until the service accepts the selection. A
    /// second tap must not enqueue it again while the first request waits.
    fn go(self: &Rc<Self>) {
        if self.sending.replace(true) {
            return;
        }
        let (this, form) = (self.clone(), self.form());
        self.error.set_visible(false);
        self.dialog.set_can_close(false);
        self.dialog.set_focus(None::<&gtk::Widget>);
        self.dialog.set_sensitive(false);
        glib::spawn_future_local(async move {
            let before = this.items.borrow().len();
            let result = this.submit(form).await;
            this.sending.set(false);
            this.dialog.set_sensitive(true);
            this.dialog.set_can_close(true);
            match result {
                Ok(()) => { this.dialog.close(); }
                Err(e) => {
                    log::warn!("[ui] sending a file: {e:#}");
                    if this.items.borrow().len() != before {
                        this.dress();
                    }
                    let why = known(&e.to_string()).unwrap_or_else(|| tr("Could not send the file").to_string());
                    this.error.set_label(&why);
                    this.error.set_visible(true);
                    this.words.grab_focus();
                    this.words.set_position(-1);
                }
            }
        });
    }

    async fn submit(&self, form: Form) -> Result<()> {
        if let Some(local_id) = &self.selection_id {
            let count = self.items.borrow().len();
            let mut files = Vec::with_capacity(count);
            for at in 0..count {
                files.push(self.file(at).await?);
            }
            return (self.send)(Step::Files(FileSelection {
                local_id: local_id.clone(),
                files,
                as_files: form.as_file,
                as_voice: form.as_voice,
                caption: self.words.text().to_string(),
                reply_to: None,
            })).await;
        }

        // An older service accepts one file at a time. Only leave the
        // unaccepted suffix in the dialog on a refusal.
        let count = self.items.borrow().len();
        let mut done = 0;
        let result = async {
            while done < count {
                let file = self.file(done).await?;
                let step = step(file.kind, Path::new(&file.path), file.mime, &self.words.text(), form);
                let is_file = matches!(step, Step::Media(_));
                (self.send)(step).await?;
                self.words.set_text("");
                done += usize::from(is_file);
            }
            Ok(())
        }.await;
        if result.is_err() {
            self.items.borrow_mut().drain(..done);
        }
        result
    }

    async fn file(&self, at: usize) -> Result<ChosenFile> {
        let item = self.items.borrow()[at].clone();
        let path = match item.source {
            Source::File(path) => path,
            Source::Picture(texture) => {
                let account = self.account.clone();
                let written = gio::spawn_blocking(move || write(&texture, &account)).await;
                let path = written.map_err(|_| anyhow!("writing the picture"))??;
                if let Some(first) = self.items.borrow_mut().get_mut(at) {
                    first.source = Source::File(path.clone());
                }
                path
            }
        };
        Ok(ChosenFile { kind: item.kind, path: path.to_string_lossy().into_owned(), mime: item.mime })
    }
}

type PendingPicture = (glib::WeakRef<gtk::Picture>, String, u32);

fn picture_of(item: &Item, side: u32, pending: &mut Vec<PendingPicture>) -> gtk::Picture {
    let picture = gtk::Picture::new();
    picture.set_can_shrink(true);
    match &item.source {
        Source::Picture(texture) => picture.set_paintable(Some(texture)),
        Source::File(path) => {
            let path = path.to_string_lossy().into_owned();
            if let Some(fitted) = pictures::kept(&path, side) {
                picture.set_paintable(Some(&fitted.texture));
            } else {
                pending.push((picture.downgrade(), path, side));
            }
        }
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(voice: bool) -> Item {
        let mime = Some("audio/ogg".to_string());
        Item { source: Source::File("/x.ogg".into()), kind: MediaKind::Audio, mime, size: None, voice }
    }

    #[test]
    fn a_voice_message_is_known_by_its_first_page() {
        let page = |codec: &[u8]| {
            let mut head = b"OggS".to_vec();
            head.resize(26, 0);
            // One segment, of the length of what follows.
            head.extend([1, codec.len() as u8]);
            head.extend(codec);
            head
        };
        assert!(is_voice(&page(b"OpusHead\x01\x01\x38\x01")));
        // Two channels, another codec, another container, and cut short.
        assert!(!is_voice(&page(b"OpusHead\x01\x02\x38\x01")));
        assert!(!is_voice(&page(b"\x01vorbis\x00\x00\x01")));
        assert!(!is_voice(b"RIFF\x00\x00\x00\x00WAVEfmt "));
        assert!(!is_voice(&page(b"OpusHead\x01")));
        assert!(!is_voice(b"OggS"));
        assert!(!is_voice(b""));
    }

    #[test]
    fn the_kind_follows_the_type_of_the_file() {
        for (mime, kind) in [
            (Some("image/png"), MediaKind::Image),
            (Some("video/mp4"), MediaKind::Video),
            (Some("audio/mpeg"), MediaKind::Audio),
            (Some("application/pdf"), MediaKind::File),
            (None, MediaKind::File),
        ] {
            assert_eq!(kind_of(mime), kind, "{mime:?}");
        }
    }

    #[test]
    fn the_switches_change_the_form_of_what_they_are_for() {
        use MediaKind::*;
        let (file, voice) = (Form { as_file: true, as_voice: false }, Form { as_file: false, as_voice: true });
        for (kind, plain, as_file, as_voice) in [
            (Image, Image, File, Image),
            (Video, Video, File, Video),
            (Audio, Audio, Audio, Voice),
            (File, File, File, File),
        ] {
            assert_eq!(leaves_as(kind, Form::default()), plain);
            assert_eq!(leaves_as(kind, file), as_file);
            assert_eq!(leaves_as(kind, voice), as_voice);
        }
    }

    #[test]
    fn a_sound_needs_a_converter_unless_it_is_a_voice_message_already() {
        assert!(can_be_voice(&[sound(true)], false));
        assert!(!can_be_voice(&[sound(true), sound(false)], false));
        assert!(can_be_voice(&[sound(true), sound(false)], true));
    }

    #[test]
    fn words_go_with_a_picture_and_before_a_sound() {
        let sent = |kind, words: &str, form| step(kind, Path::new("/x"), None, words, form);
        let Step::Media(media) = sent(MediaKind::Image, "  the sea ", Form::default()) else { panic!() };
        assert_eq!((media.kind, media.path.as_str(), media.caption.as_deref()), (MediaKind::Image, "/x", Some("the sea")));
        let Step::Media(media) = sent(MediaKind::Image, " ", Form { as_file: true, as_voice: false }) else { panic!() };
        assert_eq!((media.kind, media.caption), (MediaKind::File, None));
        for form in [Form::default(), Form { as_file: false, as_voice: true }] {
            assert_eq!(sent(MediaKind::Audio, "listen", form), Step::Text("listen".into()));
            // They went: now the sound itself.
            assert!(matches!(sent(MediaKind::Audio, "", form), Step::Media(_)));
        }
    }
}
