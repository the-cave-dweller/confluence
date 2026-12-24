//! Widgets for one message: bubble, media, voice-message player, footer.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use confluence_core::ipc::Request;
use confluence_core::model::*;

use crate::audio::Player;
use crate::client::Client;
use crate::i18n::{tr, trf};
use crate::{network, pictures, stage};

/// Longest side of an inline picture, in pixels.
const PICTURE_MAX: f64 = 260.0;
const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

pub enum Action {
    Reply(Message),
    Toast(String),
}

pub struct Context {
    pub client: Client,
    pub player: Rc<Player>,
    /// Whether incoming bubbles name their sender.
    pub group: bool,
    /// The linked accounts: they decide where a sticker can be kept.
    pub accounts: Vec<Account>,
    pub on_action: Rc<dyn Fn(Action)>,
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

fn size(bytes: u64) -> String {
    glib::format_size(bytes).to_string()
}

fn kind_name(kind: MediaKind) -> &'static str {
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

fn text_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    label.set_max_width_chars(36);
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

fn open_file(widget: &impl IsA<gtk::Widget>, path: &str) {
    let window = widget.root().and_downcast::<gtk::Window>();
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    launcher.launch(window.as_ref(), gio::Cancellable::NONE, |result| {
        if let Err(e) = result {
            log::warn!("[ui] cannot open the file: {e}");
        }
    });
}

fn fetch_button(ctx: &Context, m: &Message, media: &Media) -> gtk::Button {
    let mut text = format!("{} · {}", tr("Download"), kind_name(media.kind));
    if let Some(name) = media.file_name.as_ref().filter(|_| media.kind == MediaKind::File) {
        text = format!("{} · {name}", tr("Download"));
    }
    if let Some(bytes) = media.size {
        text = format!("{text} ({})", size(bytes));
    }
    let content = adw::ButtonContent::new();
    content.set_icon_name("folder-download-symbolic");
    content.set_label(&text);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("flat");
    let (client, account, chat, id) = (ctx.client.clone(), m.account.clone(), m.chat.clone(), m.id.clone());
    let on_action = ctx.on_action.clone();
    button.connect_clicked(move |b| {
        b.set_sensitive(false);
        let (client, on_action, b) = (client.clone(), on_action.clone(), b.clone());
        let request = Request::FetchMedia {
            account: account.clone(),
            chat: chat.clone(),
            message: id.clone(),
            part: MediaPart::Main,
        };
        glib::spawn_future_local(async move {
            // On success the message comes back with its path and the bubble
            // is rebuilt, so only failure needs handling here.
            if let Err(e) = client.request(request).await {
                b.set_sensitive(true);
                on_action(Action::Toast(format!("{e:#}")));
            }
        });
    });
    button
}

fn picture(path: &str, media: &Media) -> Option<gtk::Widget> {
    let texture = pictures::load(path)?;
    let (w, h) = (texture.width() as f64, texture.height() as f64);
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let limit = if media.kind == MediaKind::Sticker { PICTURE_MAX / 2.0 } else { PICTURE_MAX };
    let scale = (limit / w).min(limit / h).min(1.0);
    let picture = gtk::Picture::for_paintable(&texture);
    picture.set_can_shrink(true);
    picture.add_css_class("bubble-picture");
    picture.set_overflow(gtk::Overflow::Hidden);
    let click = gtk::GestureClick::new();
    let file = path.to_string();
    click.connect_released(move |g, _, _, _| {
        if let Some(picture) = g.widget().and_downcast::<gtk::Picture>()
            && !stage::tapped(&picture)
        {
            open_file(&picture, &file);
        }
    });
    picture.add_controller(click);
    // A picture asks for the size of its image, and the frames of a sticker
    // are smaller than its file. Laid over a box of a fixed size it takes
    // that size, whatever it shows and however much room there is.
    let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
    area.set_size_request((w * scale) as i32, (h * scale) as i32);
    let framed = gtk::Overlay::new();
    framed.set_child(Some(&area));
    framed.add_overlay(&picture);
    framed.set_halign(gtk::Align::Start);
    if media.kind != MediaKind::Sticker || !pictures::is_animated(path) {
        return Some(framed.upcast());
    }
    stage::animate(&picture, path, stage::Role::Listed);
    let mark = gtk::Image::from_icon_name("media-playback-start-symbolic");
    mark.add_css_class("play-mark");
    mark.set_halign(gtk::Align::End);
    mark.set_valign(gtk::Align::End);
    // A tap on it is one on the sticker.
    mark.set_can_target(false);
    stage::mark(&picture, &mark);
    framed.add_overlay(&mark);
    Some(framed.upcast())
}

/// Draws the waveform with the played part in the accent colour.
fn waveform_area(samples: Vec<u8>) -> (gtk::DrawingArea, Rc<std::cell::Cell<f64>>) {
    let progress = Rc::new(std::cell::Cell::new(0.0));
    let area = gtk::DrawingArea::new();
    area.set_content_width(150);
    area.set_content_height(28);
    area.set_valign(gtk::Align::Center);
    let shown = progress.clone();
    area.set_draw_func(move |area, cr, width, height| {
        let color = area.color();
        let bars = if samples.is_empty() { vec![30u8; 32] } else { samples.clone() };
        let step = width as f64 / bars.len() as f64;
        for (i, v) in bars.iter().enumerate() {
            let played = (i as f64 + 0.5) / bars.len() as f64 <= shown.get();
            let alpha = if played { 1.0 } else { 0.35 };
            cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, alpha);
            let h = (height as f64 * (*v as f64 / 100.0)).max(2.0);
            cr.rectangle(i as f64 * step, (height as f64 - h) / 2.0, (step - 1.0).max(1.0), h);
            let _ = cr.fill();
        }
    });
    (area, progress)
}

fn audio_player(ctx: &Context, path: &str, media: &Media) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let button = gtk::Button::from_icon_name("media-playback-start-symbolic");
    button.add_css_class("circular");
    button.set_valign(gtk::Align::Center);
    let (area, progress) = waveform_area(media.waveform.clone());
    let total = media.duration_ms.unwrap_or(0);
    let time = gtk::Label::new(Some(&duration(total)));
    time.add_css_class("numeric");
    time.add_css_class("caption");
    row.append(&button);
    row.append(&area);
    row.append(&time);

    let (player, file, on_action) = (ctx.player.clone(), path.to_string(), ctx.on_action.clone());
    button.connect_clicked(move |_| {
        if let Err(e) = player.toggle(&file) {
            log::warn!("[audio] {e:#}");
            on_action(Action::Toast(tr("Could not play the audio").to_string()));
        }
    });

    let file = path.to_string();
    let (weak_button, weak_area, weak_time) = (button.downgrade(), area.downgrade(), time.downgrade());
    ctx.player.listen(move |state| {
        let (Some(button), Some(area), Some(time)) = (weak_button.upgrade(), weak_area.upgrade(), weak_time.upgrade())
        else {
            return false;
        };
        let mine = state.path.as_deref() == Some(file.as_str());
        let playing = mine && state.playing;
        button.set_icon_name(if playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        let length = if mine && state.duration_ms > 0 { state.duration_ms } else { total };
        let fraction = if mine && length > 0 { state.position_ms as f64 / length as f64 } else { 0.0 };
        progress.set(fraction.clamp(0.0, 1.0));
        time.set_text(&duration(if mine && state.position_ms > 0 { state.position_ms } else { length }));
        area.queue_draw();
        true
    });
    row.upcast()
}

fn media_widget(ctx: &Context, m: &Message, media: &Media) -> gtk::Widget {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let body: gtk::Widget = match (local_file(media), media.kind) {
        (Some(path), MediaKind::Image | MediaKind::Sticker) => {
            picture(path, media).unwrap_or_else(|| dim_label(kind_name(media.kind)).upcast())
        }
        (Some(path), MediaKind::Voice | MediaKind::Audio) => audio_player(ctx, path, media),
        (Some(path), MediaKind::Video | MediaKind::File) => {
            let content = adw::ButtonContent::new();
            content.set_icon_name(if media.kind == MediaKind::Video { "camera-video-symbolic" } else { "mail-attachment-symbolic" });
            content.set_label(media.file_name.as_deref().unwrap_or(kind_name(media.kind)));
            let button = gtk::Button::new();
            button.set_child(Some(&content));
            button.add_css_class("flat");
            let path = path.to_string();
            button.connect_clicked(move |b| open_file(b, &path));
            button.upcast()
        }
        (None, _) => {
            let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
            // The small preview the protocol sent stands in until the download.
            if let Some(thumb) = media.thumbnail.as_deref().and_then(|t| picture(t, media)) {
                column.append(&thumb);
            }
            column.append(&fetch_button(ctx, m, media));
            column.upcast()
        }
    };
    column.append(&body);
    if let Some(caption) = media.caption.as_ref().filter(|c| !c.is_empty()) {
        column.append(&text_label(caption));
    }
    column.upcast()
}

fn status_mark(m: &Message) -> Option<gtk::Label> {
    if !m.outgoing {
        return None;
    }
    let (text, class) = match m.status {
        Delivery::Pending => ("◷", None),
        Delivery::Sent => ("✓", None),
        Delivery::Delivered => ("✓✓", None),
        Delivery::Read => ("✓✓", Some("accent")),
        Delivery::Failed => ("⚠", Some("error")),
    };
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

fn show_menu(bubble: &gtk::Box, ctx: &Context, m: &Message) {
    let popover = gtk::Popover::new();
    popover.set_parent(bubble);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let reactions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    for emoji in QUICK_REACTIONS {
        let button = gtk::Button::with_label(emoji);
        button.add_css_class("flat");
        button.add_css_class("reaction-pick");
        let mine = m.reactions.iter().any(|r| r.mine && r.emoji == emoji);
        // The popover owns its buttons: holding it from them would keep both alive.
        let (client, popover) = (ctx.client.clone(), popover.downgrade());
        let request = Request::React {
            account: m.account.clone(),
            chat: m.chat.clone(),
            message: m.id.clone(),
            // Picking the reaction already given takes it back.
            emoji: if mine { String::new() } else { emoji.to_string() },
        };
        button.connect_clicked(move |_| {
            client.send(request.clone());
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
        });
        reactions.append(&button);
    }
    column.append(&reactions);

    let entry = |icon: &str, label: &str| {
        let content = adw::ButtonContent::new();
        content.set_icon_name(icon);
        content.set_label(label);
        content.set_halign(gtk::Align::Start);
        let button = gtk::Button::new();
        button.set_child(Some(&content));
        button.add_css_class("flat");
        button
    };
    let reply = entry("mail-reply-sender-symbolic", tr("Reply"));
    let (on_action, message, pop) = (ctx.on_action.clone(), m.clone(), popover.downgrade());
    reply.connect_clicked(move |_| {
        if let Some(pop) = pop.upgrade() {
            pop.popdown();
        }
        on_action(Action::Reply(message.clone()));
    });
    column.append(&reply);

    let text = match &m.content {
        Content::Text { body } => Some(body.clone()),
        Content::Media(media) => media.caption.clone().filter(|c| !c.is_empty()),
        _ => None,
    };
    if let Some(text) = text {
        let copy = entry("edit-copy-symbolic", tr("Copy"));
        let pop = popover.downgrade();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&text);
            if let Some(pop) = pop.upgrade() {
                pop.popdown();
            }
        });
        column.append(&copy);
    }
    // A sticker can be kept, and a picture turned into one. Stickers in a
    // format that cannot be drawn here cannot be kept either.
    let keepable = match &m.content {
        Content::Media(media) => match media.kind {
            MediaKind::Sticker => media.mime.is_empty() || media.mime.starts_with("image/"),
            MediaKind::Image => true,
            _ => false,
        },
        _ => false,
    };
    if keepable {
        // One entry per linked network: the sticker is filed under it and
        // kept on that network's account too. A single network needs no name.
        let networks = network::linked(&ctx.accounts);
        for protocol in &networks {
            let label = if networks.len() == 1 {
                tr("Save to stickers").to_string()
            } else {
                trf("Save in {}", network::name_for(*protocol, &ctx.accounts))
            };
            let icon = if networks.len() == 1 { "starred-symbolic" } else { network::icon(*protocol) };
            let save = entry(icon, &label);
            let (client, on_action, pop) = (ctx.client.clone(), ctx.on_action.clone(), popover.downgrade());
            let request = Request::SaveSticker {
                account: m.account.clone(),
                chat: m.chat.clone(),
                message: m.id.clone(),
                network: Some(*protocol),
            };
            save.connect_clicked(move |_| {
                if let Some(pop) = pop.upgrade() {
                    pop.popdown();
                }
                let (client, on_action, request) = (client.clone(), on_action.clone(), request.clone());
                glib::spawn_future_local(async move {
                    match client.request(request).await {
                        Ok(_) => on_action(Action::Toast(tr("Sticker saved").to_string())),
                        Err(e) => {
                            log::warn!("[ui] saving a sticker: {e:#}");
                            on_action(Action::Toast(tr("Could not save the sticker").to_string()));
                        }
                    }
                });
            });
            column.append(&save);
        }
    }
    popover.set_child(Some(&column));
    // A popover parented by hand has to be detached by hand too.
    popover.connect_closed(|p| p.unparent());
    popover.popup();
}

/// Builds the row for a message. `quoted` is the message it replies to, when
/// that one is loaded.
pub fn build(m: &Message, ctx: &Context, quoted: Option<&Message>) -> gtk::Widget {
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
        label.set_justify(gtk::Justification::Center);
        label.add_css_class("service-line");
        label.add_css_class("caption");
        label.set_halign(gtk::Align::Center);
        return label.upcast();
    }

    let bubble = gtk::Box::new(gtk::Orientation::Vertical, 4);
    bubble.add_css_class("bubble");
    // A sticker stands on its own, without the bubble's background.
    if matches!(&m.content, Content::Media(media) if media.kind == MediaKind::Sticker && local_file(media).is_some()) {
        bubble.add_css_class("sticker");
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
        name.add_css_class("caption-heading");
        name.add_css_class("accent");
        bubble.append(&name);
    }

    if m.reply_to.is_some() {
        let quote = gtk::Box::new(gtk::Orientation::Vertical, 0);
        quote.add_css_class("quote");
        let (who, what) = match quoted {
            Some(q) => (if q.outgoing { tr("You").to_string() } else { q.sender_name.clone() }, summary(q)),
            None => (String::new(), "…".to_string()),
        };
        if !who.is_empty() {
            let who = gtk::Label::new(Some(&who));
            who.set_xalign(0.0);
            who.add_css_class("caption-heading");
            quote.append(&who);
        }
        let what = gtk::Label::new(Some(&what));
        what.set_xalign(0.0);
        what.set_ellipsize(pango::EllipsizeMode::End);
        what.set_max_width_chars(30);
        what.add_css_class("caption");
        quote.append(&what);
        bubble.append(&quote);
    }

    let body: gtk::Widget = match &m.content {
        Content::Text { body } => text_label(body).upcast(),
        Content::Media(media) => media_widget(ctx, m, media),
        Content::Deleted => {
            let label = dim_label(tr("Message deleted"));
            label.add_css_class("deleted");
            label.upcast()
        }
        Content::Unsupported { description } => dim_label(&crate::i18n::tr_dyn(description)).upcast(),
        Content::Notice { .. } | Content::Call { .. } => unreachable!("service lines returned above"),
        _ => dim_label(&m.content.preview()).upcast(),
    };
    bubble.append(&body);

    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    footer.set_halign(gtk::Align::End);
    for r in &m.reactions {
        let chip = gtk::Label::new(Some(&if r.count > 1 { format!("{} {}", r.emoji, r.count) } else { r.emoji.clone() }));
        chip.add_css_class("reaction");
        if r.mine {
            chip.add_css_class("mine");
        }
        footer.append(&chip);
    }
    let mut stamp = clock(m.ts);
    if m.edited {
        stamp = format!("{} · {stamp}", tr("edited"));
    }
    let time = gtk::Label::new(Some(&stamp));
    time.add_css_class("caption");
    time.add_css_class("dim-label");
    footer.append(&time);
    if let Some(mark) = status_mark(m) {
        footer.append(&mark);
    }
    bubble.append(&footer);

    if !matches!(m.content, Content::Deleted) && !m.id.starts_with("local-") {
        let menu_ctx = Rc::new((ctx.client.clone(), ctx.player.clone(), ctx.group, ctx.on_action.clone(), m.clone(), ctx.accounts.clone()));
        let open = {
            let weak = bubble.downgrade();
            move || {
                let Some(bubble) = weak.upgrade() else { return };
                let (client, player, group, on_action, message, accounts) = &*menu_ctx;
                let ctx = Context {
                    client: client.clone(),
                    player: player.clone(),
                    group: *group,
                    accounts: accounts.clone(),
                    on_action: on_action.clone(),
                };
                show_menu(&bubble, &ctx, message);
            }
        };
        let long_press = gtk::GestureLongPress::new();
        let open_long = open.clone();
        long_press.connect_pressed(move |_, _, _| open_long());
        bubble.add_controller(long_press);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        right_click.connect_pressed(move |_, _, _, _| open());
        bubble.add_controller(right_click);
    }

    bubble.upcast()
}

/// Whether a message's media should be downloaded as soon as it is shown:
/// pictures and voice messages are small and expected to be just there.
pub fn wants_download(m: &Message) -> bool {
    matches!(&m.content, Content::Media(media)
        if local_file(media).is_none() && matches!(media.kind, MediaKind::Image | MediaKind::Sticker | MediaKind::Voice))
}

pub fn typing_text(users: &[String], group: bool) -> String {
    match users {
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
    fn a_file_that_is_gone_is_downloaded_again() {
        let file = std::env::temp_dir().join(format!("confluence-bubbles-{}.png", std::process::id()));
        std::fs::write(&file, b"picture").unwrap();
        let downloaded = picture_message(file.to_str());
        assert!(has_file(&downloaded));
        assert!(!wants_download(&downloaded));

        // The cache was emptied: the message still names the file.
        std::fs::remove_file(&file).unwrap();
        assert!(!has_file(&downloaded));
        assert!(wants_download(&downloaded));

        let never = picture_message(None);
        assert!(!has_file(&never));
        assert!(wants_download(&never));
    }
}
