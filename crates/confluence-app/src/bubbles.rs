//! Widgets for one message: bubble, quote, body, footer and menu. Its media
//! are built in `media_tile` and `voice_widget`.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::ipc::Request;
use confluence_core::model::*;

use crate::audio::Player;
use crate::client::Client;
use crate::fit::Wrap;
use crate::i18n::{decimal_mark, tr, tr_dyn, trf};
use crate::transfers::Transfers;
use crate::{media_tile, network, pictures, voice_widget};

/// Width in characters that a line of a bubble asks for at most.
const LINE_CHARS: i32 = 36;
const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

pub enum Action {
    Reply(Message),
    Toast(String),
    /// Hear a message, from a part of its length.
    Play { message: String, from: f64 },
    /// See the media of a message, or have its file come first.
    Open(String),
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

fn media_widget(ctx: &Rc<Context>, m: &Message, media: &Media, stamp: &gtk::Widget) -> Body {
    let caption = media.caption.as_ref().filter(|c| !c.is_empty());
    // A picture nobody can draw is a file.
    let refused = media.path.as_deref().is_some_and(pictures::is_refused);
    let (body, stamped): (gtk::Widget, bool) = match media.kind {
        MediaKind::Voice | MediaKind::Audio => (voice_widget::build(ctx, m, media, stamp), true),
        MediaKind::Image | MediaKind::Video if !refused => {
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
    let Some(caption) = caption else { return Body { widget: body, stamped } };
    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    column.append(&body);
    let text = text_label(caption);
    text.add_css_class("media-caption");
    column.append(&text);
    Body { widget: column.upcast(), stamped }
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

/// The time of a message, and for one's own what became of it.
fn stamp(m: &Message) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let mut text = clock(m.ts);
    if m.edited {
        text = format!("{} · {text}", tr("edited"));
    }
    let time = gtk::Label::new(Some(&text));
    time.add_css_class("caption");
    time.add_css_class("dim-label");
    row.append(&time);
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
    row.upcast()
}

/// Why a message did not leave, as far as anybody knows.
fn not_sent(m: &Message) -> gtk::Widget {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let line = |text: &str, class: &str| {
        let label = text_label(text);
        label.set_halign(gtk::Align::End);
        label.set_justify(gtk::Justification::Right);
        label.add_css_class("caption");
        label.add_css_class(class);
        column.append(&label);
    };
    line(tr("Not sent"), "error");
    if let Some(reason) = m.error.as_deref().filter(|reason| !reason.is_empty()) {
        line(&tr_dyn(reason), "dim-label");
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
pub fn build(m: &Message, ctx: &Rc<Context>, quoted: Option<&Message>) -> gtk::Widget {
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
    if let Content::Media(media) = &m.content {
        match media.kind {
            // A sticker stands on its own, without the bubble's background.
            MediaKind::Sticker => bubble.add_css_class("sticker"),
            // A picture goes up to the edges.
            MediaKind::Image | MediaKind::Video if !media.path.as_deref().is_some_and(pictures::is_refused) => {
                bubble.add_css_class("media");
            }
            _ => {}
        }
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
            who.set_ellipsize(pango::EllipsizeMode::End);
            who.set_max_width_chars(30);
            who.add_css_class("caption-heading");
            quote.append(&who);
        }
        // One line: what it answers may have many.
        let what = gtk::Label::new(Some(&what.split_whitespace().collect::<Vec<_>>().join(" ")));
        what.set_xalign(0.0);
        what.set_ellipsize(pango::EllipsizeMode::End);
        what.set_max_width_chars(30);
        what.add_css_class("caption");
        quote.append(&what);
        bubble.append(&quote);
    }

    let stamp = stamp(m);
    let body: Body = match &m.content {
        Content::Text { body } => text_label(body).upcast::<gtk::Widget>().into(),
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
    let footer = Wrap::new(4, true);
    footer.add_css_class("bubble-footer");
    footer.set_halign(gtk::Align::End);
    for r in &m.reactions {
        let chip = gtk::Label::new(Some(&if r.count > 1 { format!("{} {}", r.emoji, r.count) } else { r.emoji.clone() }));
        // On some networks a reaction is any text.
        chip.set_ellipsize(pango::EllipsizeMode::End);
        chip.set_max_width_chars(16);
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
    if m.outgoing && m.status == Delivery::Failed {
        bubble.append(&not_sent(m));
    }

    if !matches!(m.content, Content::Deleted) && !m.id.starts_with("local-") {
        let open = {
            let (weak, ctx, message) = (bubble.downgrade(), ctx.clone(), Rc::new(m.clone()));
            move || {
                if let Some(bubble) = weak.upgrade() {
                    show_menu(&bubble, &ctx, &message);
                }
            }
        };
        let long_press = gtk::GestureLongPress::new();
        // Before the buttons in there, which take a finger at once and leave
        // nothing for later.
        long_press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let open_long = open.clone();
        long_press.connect_pressed(move |g, _, _| {
            // Letting go afterwards must not press what lies under it.
            g.set_state(gtk::EventSequenceState::Claimed);
            open_long();
        });
        bubble.add_controller(long_press);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        right_click.connect_pressed(move |_, _, _, _| open());
        bubble.add_controller(right_click);
    }

    bubble.upcast()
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
