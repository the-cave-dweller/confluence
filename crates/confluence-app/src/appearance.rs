//! The look the user chose: light or dark, accent colour, bubble colours,
//! chat background, text size. Kept in the user's configuration directory
//! and applied at once, on top of the application's own style sheet.
//!
//! Everything left unset follows the system: its light or dark preference
//! and, where the toolkit knows it, its accent colour.

use std::cell::{Cell, RefCell};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde::{Deserialize, Deserializer, Serialize};
use confluence_core::paths;

use crate::i18n::tr;
use crate::motion::{self, MediaMotion, Motion};
use crate::senders::COLORS;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    #[default]
    System,
    Light,
    Dark,
}

/// How a chat shows its network in the list.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMark {
    /// A small round mark on its picture.
    #[default]
    Badge,
    /// A strip of colour at the side of the row.
    Edge,
}

// Read by hand, as the choice about motion is: a word not known here must not
// make the whole file unreadable.
impl<'de> Deserialize<'de> for NetworkMark {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(d)?.as_str() {
            Some("edge") => NetworkMark::Edge,
            _ => NetworkMark::Badge,
        })
    }
}

/// A switch, off for anything that is no answer to it.
fn read_switch<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_bool().unwrap_or_default())
}

/// Colours are `#rrggbb`; `None` keeps the default.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Appearance {
    pub scheme: Scheme,
    pub accent: Option<String>,
    pub bubble_mine: Option<String>,
    pub bubble_theirs: Option<String>,
    pub background: Option<String>,
    /// Picture drawn behind the conversation.
    pub wallpaper: Option<String>,
    /// Text size of messages, in percent; zero keeps the default.
    pub text_percent: u32,
    /// Corner radius of bubbles, in pixels.
    pub radius: Option<u32>,
    /// Whether things move.
    pub motion: Motion,
    /// How animated stickers play; `None` follows `motion`.
    #[serde(deserialize_with = "motion::read_media")]
    pub media_motion: Option<MediaMotion>,
    pub network_mark: NetworkMark,
    /// Whether the rows of the chat list are lower.
    #[serde(deserialize_with = "read_switch")]
    pub compact: bool,
    /// What only the other interface, or a newer version, knows of: the file
    /// is one for all of them, so it is written back as it was.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// Ready-made combinations: name, accent, own bubble, others' bubble,
/// background. The first one clears every colour.
const PRESETS: [(&str, Option<[&str; 4]>); 7] = [
    ("System", None),
    ("Ocean", Some(["#1c71d8", "#1a5fb4", "#263a52", "#101a26"])),
    ("Forest", Some(["#26a269", "#1f7a4f", "#24382d", "#0f1a14"])),
    ("Sunset", Some(["#e66100", "#c64600", "#4a3026", "#1f1410"])),
    ("Grape", Some(["#9141ac", "#813d9c", "#3d2b47", "#17101c"])),
    ("Rose", Some(["#e01b6a", "#b5154f", "#fbe3ec", "#fff5f8"])),
    ("Sand", Some(["#986a44", "#e8d5b5", "#ffffff", "#f3eadb"])),
];

fn parse(color: &str) -> Option<(u8, u8, u8)> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some((part(0)?, part(2)?, part(4)?))
}

fn hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Perceived lightness, 0 to 1.
fn lightness((r, g, b): (u8, u8, u8)) -> f64 {
    (0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64) / 255.0
}

/// Text colour that reads on the given background.
fn text_on(color: (u8, u8, u8)) -> &'static str {
    if lightness(color) > 0.6 { "rgba(0, 0, 0, 0.87)" } else { "#ffffff" }
}

fn mix(a: (u8, u8, u8), b: (u8, u8, u8), share: f64) -> (u8, u8, u8) {
    let blend = |x: u8, y: u8| (x as f64 * (1.0 - share) + y as f64 * share).round() as u8;
    (blend(a.0, b.0), blend(a.1, b.1), blend(a.2, b.2))
}

/// Contrast between two colours, from 1 to 21, as WCAG defines it.
fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let luminance = |(r, g, b): (u8, u8, u8)| {
        let linear = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color`, as little changed as possible, so that it reads as text on `on`:
/// taken towards white on a dark ground and towards black on a light one.
fn readable(color: (u8, u8, u8), on: (u8, u8, u8)) -> (u8, u8, u8) {
    let (white, black) = ((255, 255, 255), (0, 0, 0));
    // On some grounds of a middling lightness not even white reads.
    let ends = if lightness(on) <= 0.6 { [white, black] } else { [black, white] };
    ends.into_iter()
        .flat_map(|end| (0..=10).map(move |step| mix(color, end, step as f64 / 10.0)))
        .find(|mixed| contrast(*mixed, on) >= 4.5)
        .unwrap_or(ends[0])
}

/// What is written on: the user's own bubbles, the others' and what is behind
/// both. Bubbles of the theme are not known here, only the toolkit's usual
/// colours for them, which is near enough.
struct Grounds {
    mine: (u8, u8, u8),
    theirs: (u8, u8, u8),
    /// Nothing is known of a picture: what stands on one has a bubble.
    behind: Option<(u8, u8, u8)>,
}

fn grounds(look: &Appearance, dark: bool, system_accent: (u8, u8, u8)) -> Grounds {
    let chosen = |color: &Option<String>| color.as_deref().and_then(parse);
    let accent = chosen(&look.accent).unwrap_or(system_accent);
    let window = if dark { (0x22, 0x22, 0x26) } else { (0xfa, 0xfa, 0xfb) };
    // A picture hides the colour.
    let ground = if look.wallpaper.is_some() { None } else { chosen(&look.background) };
    let mine = chosen(&look.bubble_mine).unwrap_or(mix(ground.unwrap_or(window), accent, 0.24));
    let theirs = chosen(&look.bubble_theirs).or(ground.map(card_on));
    let theirs = theirs.unwrap_or(if dark { mix(window, (255, 255, 255), 0.08) } else { (255, 255, 255) });
    Grounds { mine, theirs, behind: look.wallpaper.is_none().then(|| ground.unwrap_or(window)) }
}

/// The accent to write with inside the user's own bubbles and the others'.
fn bubble_accents(look: &Appearance, dark: bool, system_accent: (u8, u8, u8)) -> [(u8, u8, u8); 2] {
    let accent = look.accent.as_deref().and_then(parse).unwrap_or(system_accent);
    let on = grounds(look, dark, system_accent);
    [on.mine, on.theirs].map(|ground| readable(accent, ground))
}

/// The colours that tell people apart, on a light ground and on a dark one.
const SENDERS: [[(u8, u8, u8); COLORS]; 2] = [
    [
        (0x1a, 0x5f, 0xb4),
        (0x1b, 0x7a, 0x4f),
        (0x8f, 0x54, 0x00),
        (0xa5, 0x1d, 0x2d),
        (0x81, 0x3d, 0x9c),
        (0x63, 0x45, 0x2c),
        (0x0f, 0x6e, 0x7c),
        (0xb5, 0x15, 0x4f),
    ],
    [
        (0x99, 0xc1, 0xf1),
        (0x8f, 0xf0, 0xa4),
        (0xf9, 0xd5, 0x6e),
        (0xf8, 0xa5, 0xa0),
        (0xdc, 0x8a, 0xdd),
        (0xd9, 0xb9, 0x9b),
        (0x7f, 0xd6, 0xe0),
        (0xf7, 0xa0, 0xc0),
    ],
];

/// How much of the text's colour a quote has over the bubble it is in.
const QUOTE_TINT: f64 = 0.07;

/// The names of people in their colours, and the bar of what is quoted from
/// them, on every ground they stand on.
fn sender_css(look: &Appearance, dark: bool, system_accent: (u8, u8, u8)) -> String {
    let on = grounds(look, dark, system_accent);
    let mut out = String::new();
    // A sticker has no bubble, but for one over a picture. It comes last: it
    // is of the user or of others as well.
    let places = [("mine", Some(on.mine)), ("theirs", Some(on.theirs)), ("sticker", on.behind)];
    for (class, ground) in places {
        let Some(ground) = ground else { continue };
        let light = lightness(ground) > 0.6;
        let tinted = mix(ground, if light { (0, 0, 0) } else { (255, 255, 255) }, QUOTE_TINT);
        for (n, color) in SENDERS[usize::from(!light)].into_iter().enumerate() {
            let name = readable(color, ground);
            // The tint takes the ground of a quote nearer to its text. Where
            // that would turn the name to the other side, it stays.
            let quoted = Some(readable(color, tinted)).filter(|color| contrast(*color, ground) >= 4.5).unwrap_or(name);
            let (name, quoted) = (hex(name), hex(quoted));
            out += &format!(
                ".bubble.{class} label.sender-{n} {{ color: {name}; }}\n\
                 .bubble.{class} .quote label.sender-{n} {{ color: {quoted}; }}\n\
                 .bubble.{class} .quote.sender-{n} {{ border-left-color: {quoted}; }}\n"
            );
        }
    }
    out
}

/// The others' bubbles on a chosen background: a shade apart from it, as
/// cards are.
fn card_on(ground: (u8, u8, u8)) -> (u8, u8, u8) {
    mix(ground, (255, 255, 255), if lightness(ground) > 0.6 { 0.6 } else { 0.1 })
}

/// The style sheet for a set of choices. `dark` is whether the interface is
/// dark right now: the accent used for text has to stand out against it.
/// `system_accent` is the one in use while none is chosen.
pub fn css(look: &Appearance, dark: bool, system_accent: (u8, u8, u8)) -> String {
    let mut out = String::new();
    if let Some(accent) = look.accent.as_deref().and_then(parse) {
        // As text, the accent is lightened on dark and darkened on light.
        let standalone = if dark { mix(accent, (255, 255, 255), 0.45) } else { mix(accent, (0, 0, 0), 0.2) };
        let (bg, fg, text) = (hex(accent), text_on(accent), hex(standalone));
        out += &format!(
            "@define-color accent_bg_color {bg};\n@define-color accent_fg_color {fg};\n@define-color accent_color {text};\n\
             :root {{ --accent-bg-color: {bg}; --accent-fg-color: {fg}; --accent-color: {text}; }}\n"
        );
    }
    let background = look.background.as_deref().and_then(parse);
    let wallpaper = look.wallpaper.as_deref().and_then(|path| glib::filename_to_uri(path, None).ok());
    // Nothing is known of what a picture puts behind a bubble, so over one
    // every bubble is filled, the one around a sticker too.
    let bubble = |class: &str| format!(".bubble.{class}{}", if wallpaper.is_some() { "" } else { ":not(.sticker)" });
    for (class, color) in [("mine", &look.bubble_mine), ("theirs", &look.bubble_theirs)] {
        let (fill, text) = match (color.as_deref().and_then(parse), class) {
            (Some(color), _) => (hex(color), text_on(color)),
            // The bubbles of the theme let what is behind them through,
            // which reads on the theme's own background and not on one
            // chosen here: they become solid, with a text that reads.
            (None, "mine") if wallpaper.is_some() => ("mix(@window_bg_color, @accent_bg_color, 0.24)".to_string(), "@window_fg_color"),
            (None, "theirs") if wallpaper.is_some() => {
                let fill = if dark { "mix(@window_bg_color, white, 0.08)" } else { "@card_bg_color" };
                (fill.to_string(), "@card_fg_color")
            }
            (None, "theirs") => match background {
                Some(ground) => {
                    let card = card_on(ground);
                    (hex(card), text_on(card))
                }
                None => continue,
            },
            // The tint of the user's own bubbles reads on a plain colour
            // with the text of that colour, set below.
            (None, _) => continue,
        };
        out += &format!("{} {{ background-color: {fill}; color: {text}; }}\n", bubble(class));
    }
    // The accent inside a bubble. Left to the theme, both go together.
    if [&look.accent, &look.bubble_mine, &look.bubble_theirs, &look.background].iter().any(|c| c.as_deref().and_then(parse).is_some()) {
        let [mine, theirs] = bubble_accents(look, dark, system_accent).map(hex);
        out += &format!("@define-color bubble_mine_accent {mine};\n@define-color bubble_theirs_accent {theirs};\n");
    }
    // A sticker stands on the background, with its sender's name; over a
    // picture it has a bubble like any other.
    if wallpaper.is_some() {
        out += ".bubble.mine.sticker .accent { color: @bubble_mine_accent; }\n.bubble.theirs.sticker .accent { color: @bubble_theirs_accent; }\n";
    } else if let Some(ground) = background {
        let accent = look.accent.as_deref().and_then(parse).unwrap_or(system_accent);
        out += &format!(".bubble.sticker .accent {{ color: {}; }}\n", hex(readable(accent, ground)));
    }
    if let Some(color) = background {
        // What stands on the background itself (days, service lines, the
        // time under a sticker) takes a text that reads on it, whatever
        // the theme's own is.
        out += &format!(".chat-background {{ background-color: {}; color: {}; }}\n", hex(color), text_on(color));
    }
    if let Some(uri) = wallpaper {
        // The address goes inside a quoted string.
        let uri = uri.replace('\\', "\\\\").replace('"', "\\\"");
        out += &format!(
            ".chat-background {{ background-image: url(\"{uri}\"); background-size: cover; background-position: center; }}\n"
        );
        // Lines that stand on the picture get a ground of their own.
        out += ".chat-background .service-line { background-color: @window_bg_color; color: @window_fg_color; }\n";
    }
    if look.text_percent > 0 && look.text_percent != 100 {
        out += &format!(".bubble {{ font-size: {}%; }}\n", look.text_percent.clamp(70, 200));
    }
    if let Some(radius) = look.radius {
        let radius = radius.min(28);
        out += &format!(".bubble {{ border-radius: {radius}px; }}\n");
        // A picture lies a little inside, and its corners go along. In an album
        // only those of all of it are round.
        out += &format!(".bubble .media-tile, .bubble .media-album {{ border-radius: {}px; }}\n", radius.saturating_sub(3));
        out += ".bubble .media-album .media-tile { border-radius: 0; }\n";
    }
    if look.network_mark == NetworkMark::Edge {
        // A row has both, and one of them is seen.
        out += ".network-badge { opacity: 0; }\n.network-edge { opacity: 1; }\n";
    }
    out
}

fn file() -> PathBuf {
    paths::config_dir().join("appearance.json")
}

/// The saved choices. `None` when there are none, or they cannot be read:
/// the file may be half written.
fn read() -> Option<Appearance> {
    serde_json::from_str(&std::fs::read_to_string(file()).ok()?).ok()
}

/// The accent colour of the system. Only newer toolkits have one, so it is
/// reached by name; the others use the blue below.
const ACCENT: &str = "accent-color-rgba";

fn system_accent(manager: &adw::StyleManager) -> (u8, u8, u8) {
    let usual = (0x35, 0x84, 0xe4);
    if manager.find_property(ACCENT).is_none() {
        return usual;
    }
    manager.property_value(ACCENT).get::<gdk::RGBA>().map(bytes).unwrap_or(usual)
}

fn bytes(c: gdk::RGBA) -> (u8, u8, u8) {
    let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    (to(c.red()), to(c.green()), to(c.blue()))
}

pub struct Theme {
    look: RefCell<Appearance>,
    provider: gtk::CssProvider,
    /// Set while the dialog's controls are being filled in by the program,
    /// so that is not taken for the user changing them.
    filling: Cell<bool>,
    /// Shows the choices again in the dialog, while it is open.
    refresh: RefCell<Option<Rc<dyn Fn()>>>,
    /// Told after every change, for what is no matter of the style sheet.
    changed: RefCell<Option<Rc<dyn Fn()>>>,
    /// Tells when the file changes. It works for as long as it is held.
    monitor: RefCell<Option<gio::FileMonitor>>,
}

impl Theme {
    /// Reads the saved choices and applies them.
    pub fn load() -> Rc<Theme> {
        let theme = Rc::new(Theme {
            look: RefCell::new(read().unwrap_or_default()),
            provider: gtk::CssProvider::new(),
            filling: Cell::new(false),
            refresh: RefCell::new(None),
            changed: RefCell::new(None),
            monitor: RefCell::new(None),
        });
        if let Some(display) = gdk::Display::default() {
            // Above the application's own style sheet.
            gtk::style_context_add_provider_for_display(&display, &theme.provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        }
        // The accent used for text depends on light or dark.
        let manager = adw::StyleManager::default();
        let weak = Rc::downgrade(&theme);
        manager.connect_dark_notify(move |_| {
            if let Some(theme) = weak.upgrade() {
                theme.apply();
            }
        });
        if manager.find_property(ACCENT).is_some() {
            let weak = Rc::downgrade(&theme);
            manager.connect_notify_local(Some(ACCENT), move |_, _| {
                if let Some(theme) = weak.upgrade() {
                    theme.apply();
                }
            });
        }
        theme.apply();
        // The rows about motion say what the system has.
        let weak = Rc::downgrade(&theme);
        motion::on_change(move || {
            if let Some(theme) = weak.upgrade() {
                theme.show_again();
            }
        });
        theme.watch();
        theme
    }

    /// Follows the file: the other interface writes the same one, and may be
    /// open at the same time.
    fn watch(self: &Rc<Self>) {
        // A folder that is not there cannot be watched.
        if let Err(e) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(paths::config_dir()) {
            log::warn!("[ui] creating the settings folder: {e}");
        }
        let monitor = gio::File::for_path(file()).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
        let monitor = match monitor {
            Ok(monitor) => monitor,
            Err(e) => {
                log::warn!("[ui] watching the appearance: {e}");
                return;
            }
        };
        let weak = Rc::downgrade(self);
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(theme) = weak.upgrade() {
                theme.reread();
            }
        });
        *self.monitor.borrow_mut() = Some(monitor);
    }

    /// Takes what the file says now, unless it is what is applied already, as
    /// after every change made here.
    fn reread(&self) {
        let Some(look) = read() else { return };
        if *self.look.borrow() == look {
            return;
        }
        *self.look.borrow_mut() = look;
        self.apply();
        self.show_again();
    }

    fn show_again(&self) {
        let refresh = self.refresh.borrow().clone();
        if let Some(refresh) = refresh {
            refresh();
        }
    }

    fn apply(&self) {
        // Copied: what listens to the changes made here reads the choices.
        let look = self.look.borrow().clone();
        motion::configure(look.motion, look.media_motion);
        let manager = adw::StyleManager::default();
        manager.set_color_scheme(match look.scheme {
            Scheme::System => adw::ColorScheme::Default,
            Scheme::Light => adw::ColorScheme::ForceLight,
            Scheme::Dark => adw::ColorScheme::ForceDark,
        });
        let (dark, accent) = (manager.is_dark(), system_accent(&manager));
        self.provider.load_from_string(&(css(&look, dark, accent) + &sender_css(&look, dark, accent)));
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    /// Whether the rows of the chat list are lower.
    pub fn is_compact(&self) -> bool {
        self.look.borrow().compact
    }

    /// Runs `f` after every change of the choices.
    pub fn on_changed(&self, f: impl Fn() + 'static) {
        *self.changed.borrow_mut() = Some(Rc::new(f));
    }

    fn change(&self, change: impl FnOnce(&mut Appearance)) {
        if self.filling.get() {
            return;
        }
        change(&mut self.look.borrow_mut());
        self.apply();
        let path = file();
        let saved = path
            .parent()
            .map(std::fs::create_dir_all)
            .transpose()
            .map_err(|e| e.to_string())
            .and_then(|_| {
                let text = serde_json::to_string_pretty(&*self.look.borrow()).map_err(|e| e.to_string())?;
                // In one piece: the other interface reads it as it changes.
                gio::File::for_path(&path)
                    .replace_contents(text.as_bytes(), None, false, gio::FileCreateFlags::NONE, gio::Cancellable::NONE)
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = saved {
            log::warn!("[ui] saving the appearance: {e}");
        }
    }

    /// A colour row: a colour button and a button that goes back to the
    /// default. Returns the row and a function that shows a value in it.
    fn color_row(
        self: &Rc<Self>,
        title: &str,
        subtitle: &str,
        get: fn(&Appearance) -> &Option<String>,
        set: fn(&mut Appearance, Option<String>),
        // Named colour of the theme shown while nothing is chosen.
        fallback: &'static str,
    ) -> (adw::ActionRow, Rc<dyn Fn()>) {
        let row = adw::ActionRow::new();
        row.set_title(title);
        let button = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
        button.set_valign(gtk::Align::Center);
        let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
        reset.set_tooltip_text(Some(tr("Back to the default")));
        reset.set_valign(gtk::Align::Center);
        reset.add_css_class("flat");
        row.add_suffix(&reset);
        row.add_suffix(&button);

        // Shows the stored value: the colour, or the default's description.
        let show: Rc<dyn Fn()> = {
            let (theme, subtitle) = (self.clone(), subtitle.to_string());
            let (row, button, reset) = (row.downgrade(), button.downgrade(), reset.downgrade());
            Rc::new(move || {
                let (Some(row), Some(button), Some(reset)) = (row.upgrade(), button.upgrade(), reset.upgrade()) else { return };
                let value = get(&theme.look.borrow()).clone();
                theme.filling.set(true);
                #[allow(deprecated)]
                let shown = match value.as_deref().and_then(|c| gdk::RGBA::parse(c).ok()) {
                    Some(rgba) => Some(rgba),
                    // The theme's own colour, as the widgets resolve it.
                    None => row.style_context().lookup_color(fallback),
                };
                if let Some(rgba) = shown {
                    button.set_rgba(&rgba);
                }
                theme.filling.set(false);
                reset.set_visible(value.is_some());
                row.set_subtitle(if value.is_some() { "" } else { &subtitle });
            })
        };
        let (theme, shown) = (self.clone(), show.clone());
        button.connect_rgba_notify(move |b| {
            // Filled in by the program, not picked by the user.
            if theme.filling.get() {
                return;
            }
            let color = hex(bytes(b.rgba()));
            theme.change(|look| set(look, Some(color)));
            if !theme.filling.get() {
                shown();
            }
        });
        let (theme, shown) = (self.clone(), show.clone());
        reset.connect_clicked(move |_| {
            theme.change(|look| set(look, None));
            shown();
        });
        show();
        (row, show)
    }

    /// The rows about motion, and what shows the choices in them.
    pub fn motion_group(self: &Rc<Self>) -> (adw::PreferencesGroup, Rc<dyn Fn()>) {
        let group = adw::PreferencesGroup::new();
        group.set_title(tr("Motion"));
        let general = adw::ComboRow::new();
        general.set_title(tr("Animations"));
        general.set_model(Some(&gtk::StringList::new(&[tr("Follow the system"), tr("Always on"), tr("Off")])));
        let media = adw::ComboRow::new();
        media.set_title(tr("Animated stickers"));
        media.set_model(Some(&gtk::StringList::new(&[tr("Always play"), tr("Play on tap"), tr("Never play")])));

        let show: Rc<dyn Fn()> = {
            let (theme, general, media) = (Rc::downgrade(self), general.downgrade(), media.downgrade());
            Rc::new(move || {
                let (Some(theme), Some(general), Some(media)) = (theme.upgrade(), general.upgrade(), media.upgrade()) else { return };
                let choice = theme.look.borrow().motion;
                theme.filling.set(true);
                general.set_selected(match choice {
                    Motion::System => 0,
                    Motion::On => 1,
                    Motion::Off => 2,
                });
                let still = choice == Motion::System && !motion::is_on();
                general.set_subtitle(if still { tr("The system has them off") } else { "" });
                media.set_selected(match motion::media() {
                    MediaMotion::Always => 0,
                    MediaMotion::Tap => 1,
                    MediaMotion::Never => 2,
                });
                theme.filling.set(false);
            })
        };
        show();

        let theme = self.clone();
        general.connect_selected_notify(move |row| {
            if theme.filling.get() {
                return;
            }
            let chosen = match row.selected() {
                1 => Motion::On,
                2 => Motion::Off,
                _ => Motion::System,
            };
            // What stickers do may follow from it: both rows are shown again.
            theme.change(|look| look.motion = chosen);
        });
        let theme = self.clone();
        media.connect_selected_notify(move |row| {
            if theme.filling.get() {
                return;
            }
            let chosen = match row.selected() {
                0 => MediaMotion::Always,
                1 => MediaMotion::Tap,
                _ => MediaMotion::Never,
            };
            theme.change(|look| look.media_motion = Some(chosen));
        });
        group.add(&general);
        group.add(&media);
        (group, show)
    }

    /// The rows about the chat list, and what shows the choices in them.
    pub fn chat_list_group(self: &Rc<Self>) -> (adw::PreferencesGroup, Rc<dyn Fn()>) {
        let group = adw::PreferencesGroup::new();
        group.set_title(tr("Chat list"));
        let mark = adw::ComboRow::new();
        mark.set_title(tr("Network mark"));
        mark.set_model(Some(&gtk::StringList::new(&[tr("Badge"), tr("Coloured edge")])));
        let compact = adw::SwitchRow::new();
        compact.set_title(tr("Compact list"));

        let show: Rc<dyn Fn()> = {
            let (theme, mark, compact) = (Rc::downgrade(self), mark.downgrade(), compact.downgrade());
            Rc::new(move || {
                let (Some(theme), Some(mark), Some(compact)) = (theme.upgrade(), mark.upgrade(), compact.upgrade()) else { return };
                let (choice, low) = (theme.look.borrow().network_mark, theme.is_compact());
                theme.filling.set(true);
                mark.set_selected(match choice {
                    NetworkMark::Badge => 0,
                    NetworkMark::Edge => 1,
                });
                compact.set_active(low);
                theme.filling.set(false);
            })
        };
        show();

        let theme = self.clone();
        mark.connect_selected_notify(move |row| {
            let chosen = if row.selected() == 1 { NetworkMark::Edge } else { NetworkMark::Badge };
            theme.change(|look| look.network_mark = chosen);
        });
        let theme = self.clone();
        compact.connect_active_notify(move |row| {
            let chosen = row.is_active();
            theme.change(|look| look.compact = chosen);
        });
        group.add(&mark);
        group.add(&compact);
        (group, show)
    }

    /// The page of the settings with all of it. It follows the choices for as
    /// long as it is there.
    pub fn page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        page.set_title(tr("Appearance"));
        page.set_icon_name(Some("applications-graphics-symbolic"));

        // Light or dark.
        let scheme_group = adw::PreferencesGroup::new();
        scheme_group.set_title(tr("Theme"));
        let scheme = adw::ComboRow::new();
        scheme.set_title(tr("Light or dark"));
        scheme.set_model(Some(&gtk::StringList::new(&[tr("Follow the system"), tr("Light"), tr("Dark")])));
        let theme = self.clone();
        scheme.connect_selected_notify(move |row| {
            let chosen = match row.selected() {
                1 => Scheme::Light,
                2 => Scheme::Dark,
                _ => Scheme::System,
            };
            theme.change(|look| look.scheme = chosen);
        });
        scheme_group.add(&scheme);

        // Colours.
        let colors = adw::PreferencesGroup::new();
        colors.set_title(tr("Colours"));
        let rows = [
            self.color_row(tr("Accent colour"), tr("The system's"), |l| &l.accent, |l, v| l.accent = v, "accent_bg_color"),
            self.color_row(tr("My bubbles"), tr("From the accent colour"), |l| &l.bubble_mine, |l, v| l.bubble_mine = v, "accent_bg_color"),
            self.color_row(tr("Bubbles I receive"), tr("From the theme"), |l| &l.bubble_theirs, |l, v| l.bubble_theirs = v, "card_bg_color"),
            self.color_row(tr("Chat background"), tr("From the theme"), |l| &l.background, |l, v| l.background = v, "window_bg_color"),
        ];
        let refresh: Vec<Rc<dyn Fn()>> = rows.iter().map(|(_, show)| show.clone()).collect();
        for (row, _) in &rows {
            colors.add(row);
        }

        // Background picture.
        let wallpaper = adw::ActionRow::new();
        // Its subtitle is the name of a file, which is not markup.
        wallpaper.set_use_markup(false);
        wallpaper.set_title(tr("Background picture"));
        let choose = gtk::Button::with_label(tr("Choose…"));
        choose.set_valign(gtk::Align::Center);
        let clear = gtk::Button::from_icon_name("edit-undo-symbolic");
        clear.set_tooltip_text(Some(tr("Back to the default")));
        clear.set_valign(gtk::Align::Center);
        clear.add_css_class("flat");
        wallpaper.add_suffix(&clear);
        wallpaper.add_suffix(&choose);
        let show_wallpaper: Rc<dyn Fn()> = {
            let (theme, row, clear) = (self.clone(), wallpaper.downgrade(), clear.downgrade());
            Rc::new(move || {
                let (Some(row), Some(clear)) = (row.upgrade(), clear.upgrade()) else { return };
                let path = theme.look.borrow().wallpaper.clone();
                clear.set_visible(path.is_some());
                let name = path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
                row.set_subtitle(name.as_deref().unwrap_or(tr("None")));
            })
        };
        show_wallpaper();
        let (theme, shown, anchor) = (self.clone(), show_wallpaper.clone(), page.downgrade());
        choose.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(tr("Pictures")));
            filter.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let picker = gtk::FileDialog::new();
            picker.set_filters(Some(&filters));
            let window = anchor.upgrade().and_then(|page| page.root()).and_downcast::<gtk::Window>();
            let (theme, shown) = (theme.clone(), shown.clone());
            picker.open(window.as_ref(), gio::Cancellable::NONE, move |result| {
                if let Some(path) = result.ok().and_then(|f| f.path()) {
                    theme.change(|look| look.wallpaper = Some(path.to_string_lossy().into_owned()));
                    shown();
                }
            });
        });
        let (theme, shown) = (self.clone(), show_wallpaper.clone());
        clear.connect_clicked(move |_| {
            theme.change(|look| look.wallpaper = None);
            shown();
        });
        colors.add(&wallpaper);

        // Ready-made combinations.
        let presets = adw::PreferencesGroup::new();
        presets.set_title(tr("Ready-made themes"));
        let swatches = gtk::FlowBox::new();
        swatches.set_selection_mode(gtk::SelectionMode::None);
        swatches.set_max_children_per_line(7);
        swatches.set_min_children_per_line(3);
        swatches.set_homogeneous(true);
        for (name, preset) in PRESETS {
            let button = gtk::Button::new();
            let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dot.set_size_request(36, 36);
            dot.set_halign(gtk::Align::Center);
            dot.add_css_class("theme-swatch");
            if let Some([accent, ..]) = preset {
                // Each swatch carries its own colour.
                let own = gtk::CssProvider::new();
                own.load_from_string(&format!(".theme-swatch {{ background-color: {accent}; }}"));
                #[allow(deprecated)]
                dot.style_context().add_provider(&own, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
            } else {
                dot.add_css_class("system");
            }
            content.append(&dot);
            let label = gtk::Label::new(Some(tr(name)));
            label.add_css_class("caption");
            content.append(&label);
            button.set_child(Some(&content));
            button.add_css_class("flat");
            let (theme, refresh, shown) = (self.clone(), refresh.clone(), show_wallpaper.clone());
            button.connect_clicked(move |_| {
                theme.change(|look| {
                    let colors = preset.map(|c| c.map(|v| Some(v.to_string())));
                    let [accent, mine, theirs, background] = colors.unwrap_or([None, None, None, None]);
                    look.accent = accent;
                    look.bubble_mine = mine;
                    look.bubble_theirs = theirs;
                    look.background = background;
                    look.wallpaper = None;
                });
                for show in &refresh {
                    show();
                }
                shown();
            });
            swatches.insert(&button, -1);
        }
        presets.add(&swatches);

        // Messages.
        let messages = adw::PreferencesGroup::new();
        messages.set_title(tr("Messages"));
        let text = adw::SpinRow::with_range(70.0, 200.0, 5.0);
        text.set_title(tr("Text size"));
        // Its text has a sign that is no digit.
        text.set_numeric(false);
        text.connect_output(|row| {
            row.set_text(&format!("{} %", row.value().round()));
            true
        });
        // What is no number changes nothing.
        text.connect_input(|row| Some(Ok(percent(&row.text()).unwrap_or(row.value()))));
        let theme = self.clone();
        text.connect_value_notify(move |row| {
            let value = row.value().round() as u32;
            theme.change(|look| look.text_percent = if value == 100 { 0 } else { value });
        });
        messages.add(&text);
        let radius = adw::SpinRow::with_range(0.0, 28.0, 1.0);
        radius.set_title(tr("Bubble corners"));
        let theme = self.clone();
        radius.connect_value_notify(move |row| {
            let value = row.value().round() as u32;
            theme.change(|look| look.radius = if value == 16 { None } else { Some(value) });
        });
        messages.add(&radius);
        let (chat_list, show_chat_list) = self.chat_list_group();
        let (motion, show_motion) = self.motion_group();

        // The choices, in every control.
        let theme = self.clone();
        let fill: Rc<dyn Fn()> = Rc::new(move || {
            let look = theme.look.borrow().clone();
            theme.filling.set(true);
            scheme.set_selected(match look.scheme {
                Scheme::System => 0,
                Scheme::Light => 1,
                Scheme::Dark => 2,
            });
            text.set_value(if look.text_percent == 0 { 100.0 } else { look.text_percent as f64 });
            radius.set_value(look.radius.unwrap_or(16) as f64);
            theme.filling.set(false);
            for show in &refresh {
                show();
            }
            show_wallpaper();
            show_chat_list();
            show_motion();
        });
        fill();
        let (weak, own) = (Rc::downgrade(self), Rc::downgrade(&fill));
        *self.refresh.borrow_mut() = Some(fill);
        page.connect_destroy(move |_| {
            // Another page may have taken its place already.
            let Some((theme, own)) = weak.upgrade().zip(own.upgrade()) else { return };
            if theme.refresh.borrow().as_ref().is_some_and(|other| Rc::ptr_eq(other, &own)) {
                theme.refresh.take();
            }
        });

        page.add(&scheme_group);
        page.add(&presets);
        page.add(&colors);
        page.add(&messages);
        page.add(&chat_list);
        page.add(&motion);
        page
    }
}

/// The number somebody wrote for a percentage, with or without its sign.
fn percent(written: &str) -> Option<f64> {
    written.replace('%', "").trim().replace(',', ".").parse::<f64>().ok().filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the toolkit's own accent.
    fn css(look: &Appearance, dark: bool) -> String {
        super::css(look, dark, (0x35, 0x84, 0xe4))
    }

    #[test]
    fn the_accent_reads_on_any_bubble() {
        // Six steps of each of the three.
        let level = |step: u8| step * 0x33;
        let all: Vec<_> = (0..216u8).map(|i| (level(i / 36), level(i / 6 % 6), level(i % 6))).collect();
        for on in &all {
            for color in &all {
                assert!(contrast(readable(*color, *on), *on) >= 4.5, "{color:?} on {on:?}");
            }
        }
        // One that reads already is left as it is.
        assert_eq!(readable((0x1a, 0x5f, 0xb4), (255, 255, 255)), (0x1a, 0x5f, 0xb4));
        // Lighter on a dark ground, darker on a light one.
        assert!(lightness(readable((0x1c, 0x71, 0xd8), (0x26, 0x3a, 0x52))) > lightness((0x1c, 0x71, 0xd8)));
        assert!(lightness(readable((0xff, 0xee, 0x00), (255, 255, 255))) < lightness((0xff, 0xee, 0x00)));
    }

    #[test]
    fn contrast_is_that_of_the_guidelines() {
        assert!((contrast((0, 0, 0), (255, 255, 255)) - 21.0).abs() < 1e-9);
        assert!((contrast((9, 9, 9), (9, 9, 9)) - 1.0).abs() < 1e-9);
        // The grey known as the lightest that reads on white.
        assert!((contrast((0x76, 0x76, 0x76), (255, 255, 255)) - 4.54).abs() < 0.01);
    }

    #[test]
    fn bubbles_get_an_accent_of_their_own() {
        let written = |sheet: &str, name: &str| {
            let from = sheet.split(&format!("@define-color {name} ")).nth(1)?;
            parse(from.split(';').next()?)
        };
        // Every ready-made theme, light and dark: ticks, names and quotes
        // read on both bubbles.
        for (name, colors) in PRESETS {
            let Some([accent, mine, theirs, background]) = colors else { continue };
            let look = Appearance {
                accent: Some(accent.into()),
                bubble_mine: Some(mine.into()),
                bubble_theirs: Some(theirs.into()),
                background: Some(background.into()),
                ..Appearance::default()
            };
            for dark in [true, false] {
                let sheet = css(&look, dark);
                for (color, bubble) in [("bubble_mine_accent", mine), ("bubble_theirs_accent", theirs)] {
                    let color = written(&sheet, color).unwrap_or_else(|| panic!("{name}: {sheet}"));
                    assert!(contrast(color, parse(bubble).unwrap()) >= 4.5, "{name}: {sheet}");
                }
            }
        }
        // One colour alone is enough for them to be worked out, and the
        // accent is then the system's.
        let look = Appearance { bubble_mine: Some("#c64600".into()), ..Appearance::default() };
        let red = super::css(&look, false, (0xe6, 0x2d, 0x42));
        assert_ne!(written(&red, "bubble_theirs_accent"), written(&css(&look, false), "bubble_theirs_accent"));
        // Sizes and pictures leave the theme's.
        let look = Appearance { wallpaper: Some("/a.jpg".into()), radius: Some(4), ..Appearance::default() };
        assert!(!css(&look, true).contains("@define-color"));
    }

    #[test]
    fn the_name_over_a_sticker_reads_on_the_background() {
        let on = |sheet: &str| parse(sheet.split(".bubble.sticker .accent { color: ").nth(1)?.split(';').next()?);
        for (name, colors) in PRESETS {
            let Some([accent, _, _, background]) = colors else { continue };
            let look = Appearance { accent: Some(accent.into()), background: Some(background.into()), ..Appearance::default() };
            for dark in [true, false] {
                let sheet = css(&look, dark);
                assert!(contrast(on(&sheet).unwrap(), parse(background).unwrap()) >= 4.5, "{name}: {sheet}");
            }
        }
        // Over a picture the sticker has a bubble, and its accent.
        let look = Appearance { wallpaper: Some("/a.jpg".into()), background: Some("#101a26".into()), ..Appearance::default() };
        let sheet = css(&look, false);
        assert!(on(&sheet).is_none(), "{sheet}");
        assert!(sheet.contains(".bubble.theirs.sticker .accent { color: @bubble_theirs_accent; }"), "{sheet}");
    }

    #[test]
    fn a_percentage_is_read_as_it_is_written() {
        assert_eq!(["100 %", "105%", " 90 ", "87,5 %"].map(percent), [Some(100.0), Some(105.0), Some(90.0), Some(87.5)]);
        assert_eq!(["", "%", "big", "1 0", "inf", "nan"].map(percent), [None; 6]);
    }

    #[test]
    fn names_have_colours_that_read_wherever_they_stand() {
        let chosen = |colors: &Option<[&str; 4]>| match colors {
            Some([accent, mine, theirs, background]) => Appearance {
                accent: Some(accent.to_string()),
                bubble_mine: Some(mine.to_string()),
                bubble_theirs: Some(theirs.to_string()),
                background: Some(background.to_string()),
                ..Appearance::default()
            },
            None => Appearance::default(),
        };
        let written = |sheet: &str, rule: &str| {
            let from = sheet.split(&format!("{rule} {{ ")).nth(1)?;
            parse(from.split(": ").nth(1)?.split(';').next()?)
        };
        for (name, colors) in PRESETS {
            for dark in [true, false] {
                for wallpaper in [None, Some("/a.jpg".to_string())] {
                    let look = Appearance { wallpaper: wallpaper.clone(), ..chosen(&colors) };
                    let sheet = sender_css(&look, dark, (0x35, 0x84, 0xe4));
                    let on = grounds(&look, dark, (0x35, 0x84, 0xe4));
                    for (class, ground) in [("mine", Some(on.mine)), ("theirs", Some(on.theirs)), ("sticker", on.behind)] {
                        for n in 0..COLORS {
                            let own = written(&sheet, &format!(".bubble.{class} label.sender-{n}"));
                            let quoted = written(&sheet, &format!(".bubble.{class} .quote label.sender-{n}"));
                            let bar = written(&sheet, &format!(".bubble.{class} .quote.sender-{n}"));
                            assert_eq!((own.is_some(), quoted), (ground.is_some(), bar), "{name}: {sheet}");
                            for (color, ground) in [own, quoted].into_iter().flatten().zip([ground; 2].into_iter().flatten()) {
                                assert!(contrast(color, ground) >= 4.5, "{name}, {class} {n}: {sheet}");
                            }
                        }
                    }
                }
            }
        }
        // On the plain bubbles they are what they were chosen to be.
        for (dark, colors) in [(false, SENDERS[0]), (true, SENDERS[1])] {
            let sheet = sender_css(&Appearance::default(), dark, (0x35, 0x84, 0xe4));
            for (n, color) in colors.into_iter().enumerate() {
                assert_eq!(written(&sheet, &format!(".bubble.theirs label.sender-{n}")), Some(color));
            }
        }
    }

    #[test]
    fn pictures_follow_the_corners_of_their_bubble() {
        let of = |radius| css(&Appearance { radius: Some(radius), ..Appearance::default() }, true);
        assert!(of(20).contains(".bubble .media-tile, .bubble .media-album { border-radius: 17px; }"));
        assert!(of(2).contains(".bubble .media-tile, .bubble .media-album { border-radius: 0px; }"));
        assert!(of(20).ends_with(".bubble .media-album .media-tile { border-radius: 0; }\n"));
    }

    #[test]
    fn defaults_add_no_rules() {
        assert_eq!(css(&Appearance::default(), true), "");
        assert_eq!(css(&Appearance { text_percent: 100, ..Appearance::default() }, false), "");
    }

    #[test]
    fn one_mark_of_the_network_is_seen() {
        let look = Appearance { network_mark: NetworkMark::Edge, ..Appearance::default() };
        assert_eq!(css(&look, true), ".network-badge { opacity: 0; }\n.network-edge { opacity: 1; }\n");
        assert!(serde_json::to_string(&look).unwrap().contains(r#""network_mark":"edge""#));
        let read = |text: &str| serde_json::from_str::<Appearance>(text).unwrap().network_mark;
        assert_eq!(read(r#"{"network_mark":"edge"}"#), NetworkMark::Edge);
        for text in ["{}", r#"{"network_mark":"badge"}"#, r#"{"network_mark":"sparkle"}"#, r#"{"network_mark":7}"#] {
            assert_eq!(read(text), NetworkMark::Badge, "{text}");
        }
    }

    #[test]
    fn the_list_is_compact_when_the_file_says_so() {
        let look = Appearance { compact: true, ..Appearance::default() };
        assert!(serde_json::to_string(&look).unwrap().contains(r#""compact":true"#));
        // It is no matter of the style sheet.
        assert_eq!(css(&look, true), "");
        let read = |text: &str| serde_json::from_str::<Appearance>(text).unwrap();
        assert!(read(r#"{"compact":true}"#).compact);
        for text in ["{}", r#"{"compact":false}"#, r#"{"compact":"yes"}"#, r#"{"compact":null}"#] {
            assert_eq!(read(text), Appearance::default(), "{text}");
        }
    }

    #[test]
    fn colors_get_readable_text() {
        let look = Appearance {
            accent: Some("#ffee00".into()),
            bubble_mine: Some("#102030".into()),
            bubble_theirs: Some("#f0f0f0".into()),
            ..Appearance::default()
        };
        let sheet = css(&look, true);
        assert!(sheet.contains("@define-color accent_bg_color #ffee00;"));
        // Dark text on the light accent, light text on the dark bubble.
        assert!(sheet.contains("@define-color accent_fg_color rgba(0, 0, 0, 0.87);"));
        assert!(sheet.contains(".bubble.mine:not(.sticker) { background-color: #102030; color: #ffffff; }"));
        assert!(sheet.contains(".bubble.theirs:not(.sticker) { background-color: #f0f0f0; color: rgba(0, 0, 0, 0.87); }"));
    }

    #[test]
    fn a_background_colour_brings_its_own_text() {
        // A light background under a dark interface.
        let look = Appearance { background: Some("#fff5f8".into()), ..Appearance::default() };
        let sheet = css(&look, true);
        assert!(sheet.contains(".chat-background { background-color: #fff5f8; color: rgba(0, 0, 0, 0.87); }"), "{sheet}");
        // The others' bubbles are solid and readable on it; the tint of the
        // user's own is left to read with the background's text.
        assert!(sheet.contains(".bubble.theirs:not(.sticker) { background-color: #fffbfc; color: rgba(0, 0, 0, 0.87); }"), "{sheet}");
        assert!(!sheet.contains(".bubble.mine"), "{sheet}");

        // A dark one under a light interface, with a bubble colour chosen.
        let look = Appearance {
            background: Some("#101a26".into()),
            bubble_theirs: Some("#263a52".into()),
            ..Appearance::default()
        };
        let sheet = css(&look, false);
        assert!(sheet.contains(".chat-background { background-color: #101a26; color: #ffffff; }"), "{sheet}");
        assert!(sheet.contains(".bubble.theirs:not(.sticker) { background-color: #263a52; color: #ffffff; }"), "{sheet}");
        let derived = css(&Appearance { background: Some("#101a26".into()), ..Appearance::default() }, false);
        assert!(derived.contains(".bubble.theirs:not(.sticker) { background-color: #28313c; color: #ffffff; }"), "{derived}");
    }

    #[test]
    fn over_a_picture_bubbles_and_lines_are_solid() {
        let look = Appearance { wallpaper: Some("/home/user/Pictures/sea.jpg".into()), ..Appearance::default() };
        for dark in [true, false] {
            let sheet = css(&look, dark);
            assert!(sheet.contains("background-image: url(\"file:///home/user/Pictures/sea.jpg\")"), "{sheet}");
            // No bubble lets the picture through, a sticker's neither.
            assert!(sheet.contains(".bubble.mine { background-color: mix(@window_bg_color, @accent_bg_color, 0.24); color: @window_fg_color; }"), "{sheet}");
            let theirs = if dark { "mix(@window_bg_color, white, 0.08)" } else { "@card_bg_color" };
            assert!(sheet.contains(&format!(".bubble.theirs {{ background-color: {theirs}; color: @card_fg_color; }}")), "{sheet}");
            assert!(!sheet.contains(":not(.sticker)"), "{sheet}");
            assert!(sheet.contains(".chat-background .service-line { background-color: @window_bg_color; color: @window_fg_color; }"), "{sheet}");
        }
        // A chosen bubble colour fills the sticker's bubble as well.
        let chosen = Appearance { bubble_mine: Some("#102030".into()), ..look };
        assert!(css(&chosen, true).contains(".bubble.mine { background-color: #102030; color: #ffffff; }"));
    }

    #[test]
    fn every_ready_made_theme_reads_on_its_background() {
        for (name, colors) in PRESETS {
            let Some([_, mine, theirs, background]) = colors else { continue };
            let look = Appearance {
                bubble_mine: Some(mine.into()),
                bubble_theirs: Some(theirs.into()),
                background: Some(background.into()),
                ..Appearance::default()
            };
            let ground = parse(background).unwrap();
            let text = if lightness(ground) > 0.6 { "rgba(0, 0, 0, 0.87)" } else { "#ffffff" };
            // Whatever the interface is, light or dark.
            for dark in [true, false] {
                let sheet = css(&look, dark);
                assert!(sheet.contains(&format!(".chat-background {{ background-color: {background}; color: {text}; }}")), "{name}: {sheet}");
            }
        }
    }

    #[test]
    fn bad_values_are_ignored_and_sizes_bounded() {
        let look = Appearance {
            accent: Some("red; } * { color: blue".into()),
            background: Some("#12345".into()),
            text_percent: 900,
            radius: Some(400),
            ..Appearance::default()
        };
        let sheet = css(&look, false);
        assert!(!sheet.contains("accent"));
        assert!(!sheet.contains("chat-background"));
        assert!(sheet.contains("font-size: 200%"));
        assert!(sheet.contains("border-radius: 28px"));
    }

    #[test]
    fn settings_survive_a_round_trip_and_old_files() {
        let look = Appearance { scheme: Scheme::Dark, accent: Some("#1c71d8".into()), radius: Some(8), ..Appearance::default() };
        let text = serde_json::to_string(&look).unwrap();
        assert_eq!(serde_json::from_str::<Appearance>(&text).unwrap(), look);
        // A file from a version with fewer settings still loads.
        assert_eq!(serde_json::from_str::<Appearance>(r#"{"scheme":"light"}"#).unwrap().scheme, Scheme::Light);
    }

    #[test]
    fn words_not_known_yet_lose_nothing() {
        // A choice of a newer version is as if there were none, and the rest
        // of the file stands.
        let look: Appearance = serde_json::from_str(r#"{"scheme":"dark","motion":"later","media_motion":"backwards"}"#).unwrap();
        assert_eq!((look.scheme, look.motion, look.media_motion), (Scheme::Dark, Motion::System, None));
        let look: Appearance = serde_json::from_str(r#"{"motion":"off","media_motion":"always"}"#).unwrap();
        assert_eq!((look.motion, look.media_motion), (Motion::Off, Some(MediaMotion::Always)));
    }

    #[test]
    fn what_another_interface_saved_is_written_back() {
        let look: Appearance = serde_json::from_str(r#"{"radius":8,"pattern":"dots","tails":{"drawn":true}}"#).unwrap();
        assert_eq!(look.radius, Some(8));
        let text = serde_json::to_string(&Appearance { radius: None, ..look }).unwrap();
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!((back["pattern"].as_str(), back["tails"]["drawn"].as_bool()), (Some("dots"), Some(true)));
        assert!(back["radius"].is_null());
    }
}
