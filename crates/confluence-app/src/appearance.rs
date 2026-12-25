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

use crate::backdrop::{self, Pattern};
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

/// How a bubble points at who sent it.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tails {
    /// With one corner that is hardly round.
    #[default]
    Corner,
    /// With a tail outside of it.
    Drawn,
}

impl<'de> Deserialize<'de> for Tails {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(d)?.as_str() {
            Some("drawn") => Tails::Drawn,
            _ => Tails::Corner,
        })
    }
}

/// What of the look is no matter of the style sheet, but of what a
/// conversation is made of.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Manner {
    /// Bubbles have a tail outside of them.
    pub tails: bool,
    /// Every message shows its time, and not only the last of those that belong
    /// together.
    pub times: bool,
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
    /// The ready-made theme whose colours are used. The four below are then
    /// those of it that were on show when it was chosen, for whoever does not
    /// know the theme.
    pub preset: Option<String>,
    pub accent: Option<String>,
    pub bubble_mine: Option<String>,
    pub bubble_theirs: Option<String>,
    pub background: Option<String>,
    /// Picture drawn behind the conversation.
    pub wallpaper: Option<String>,
    /// What is behind it while there is no picture.
    pub pattern: Pattern,
    /// Text size of messages, in percent; zero keeps the default.
    pub text_percent: u32,
    /// Corner radius of bubbles, in pixels.
    pub radius: Option<u32>,
    pub tails: Tails,
    /// Whether every message shows its time.
    #[serde(deserialize_with = "read_switch")]
    pub time_always: bool,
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

/// The colours of a ready-made theme.
enum Colors {
    /// Those of the system.
    System,
    /// Own bubbles have all of the accent, and the rest is the system's.
    Solid,
    /// An accent, and then own bubble, others' bubble and background: in a light
    /// interface and in a dark one.
    Sets { accent: &'static str, light: [&'static str; 3], dark: [&'static str; 3] },
}

/// The theme with the accent in own bubbles.
const SOLID: &str = "Solid";

/// The accents that the system offers.
const ACCENTS: [(u8, u8, u8); 9] = [
    (0x35, 0x84, 0xe4),
    (0x21, 0x90, 0xa4),
    (0x3a, 0x94, 0x4a),
    (0xc8, 0x88, 0x00),
    (0xed, 0x5b, 0x00),
    (0xe6, 0x2d, 0x42),
    (0xd5, 0x61, 0x99),
    (0x91, 0x41, 0xac),
    (0x6f, 0x83, 0x96),
];

const PRESETS: [(&str, Colors); 8] = [
    ("System", Colors::System),
    (
        "Ocean",
        Colors::Sets { accent: "#1c71d8", light: ["#d0e3fa", "#ffffff", "#e8f0fa"], dark: ["#1a5fb4", "#263a52", "#101a26"] },
    ),
    (
        "Forest",
        Colors::Sets { accent: "#26a269", light: ["#cdeed9", "#ffffff", "#e9f4ed"], dark: ["#1f7a4f", "#24382d", "#0f1a14"] },
    ),
    (
        "Sunset",
        Colors::Sets { accent: "#e66100", light: ["#fde0c8", "#ffffff", "#fbf0e8"], dark: ["#c64600", "#4a3026", "#1f1410"] },
    ),
    (
        "Grape",
        Colors::Sets { accent: "#9141ac", light: ["#ecd9f3", "#ffffff", "#f5eef8"], dark: ["#813d9c", "#3d2b47", "#17101c"] },
    ),
    (
        "Rose",
        Colors::Sets { accent: "#e01b6a", light: ["#fbd0de", "#ffffff", "#fff5f8"], dark: ["#b5154f", "#43242f", "#1f1016"] },
    ),
    (
        "Sand",
        Colors::Sets { accent: "#986a44", light: ["#e8d5b5", "#ffffff", "#f3eadb"], dark: ["#6b4a2e", "#3a3026", "#1c1712"] },
    ),
    (SOLID, Colors::Solid),
];

/// What `Rose` was when a theme had one set of colours for light and dark. The
/// others had one of the two they have now.
const OLD_ROSE: [&str; 4] = ["#e01b6a", "#b5154f", "#fbe3ec", "#fff5f8"];

impl Appearance {
    /// The colours one can choose: accent, own bubble, others' bubble and
    /// background.
    fn colors(&self) -> [Option<&str>; 4] {
        [&self.accent, &self.bubble_mine, &self.bubble_theirs, &self.background].map(Option::as_deref)
    }

    fn set_colors(&mut self, colors: [Option<String>; 4]) {
        [self.accent, self.bubble_mine, self.bubble_theirs, self.background] = colors;
    }

    /// Whether the colours are those of a ready-made theme. `system_accent` is
    /// the one in use while none is chosen.
    fn is_of(&self, colors: &Colors, system_accent: (u8, u8, u8)) -> bool {
        match colors {
            Colors::System => self.colors() == [None; 4],
            Colors::Solid => match self.colors() {
                [accent, Some(mine), None, None] => match accent.and_then(parse) {
                    Some(accent) => solid(accent) == mine,
                    // The system may have had another one of its own then.
                    None => ACCENTS.into_iter().chain([system_accent]).any(|accent| solid(accent) == mine),
                },
                _ => false,
            },
            Colors::Sets { accent, light, dark } => {
                [light, dark].into_iter().any(|[mine, theirs, background]| self.colors() == [accent, mine, theirs, background].map(|c| Some(*c)))
            }
        }
    }

    /// The ready-made theme as the colours beside its name tell. Whoever does
    /// not know of the name changes only them, and files from before have no
    /// name. One that is not known here stays, and so do its colours.
    fn settled(mut self, system_accent: (u8, u8, u8)) -> Appearance {
        let named = self.preset.as_deref().map(|name| PRESETS.iter().find(|(known, _)| *known == name));
        let stands = match named {
            Some(Some((_, colors))) => self.is_of(colors, system_accent),
            Some(None) => true,
            None => false,
        };
        if !stands {
            let sets = PRESETS.iter().filter(|(_, colors)| matches!(colors, Colors::Sets { .. }));
            let old = (self.colors() == OLD_ROSE.map(Some)).then_some("Rose");
            self.preset = sets.clone().find(|(_, colors)| self.is_of(colors, system_accent)).map(|(name, _)| *name).or(old).map(str::to_string);
        }
        self
    }

    /// These choices with the colours of their ready-made theme, as it is in a
    /// light or a dark interface. `system_accent` is the one in use while none is
    /// chosen.
    fn worn(&self, dark: bool, system_accent: (u8, u8, u8)) -> Appearance {
        let mut look = self.clone();
        let Some((_, colors)) = PRESETS.iter().find(|(name, _)| self.preset.as_deref() == Some(*name)) else { return look };
        look.set_colors(match colors {
            Colors::System => [None, None, None, None],
            Colors::Solid => {
                let accent = self.accent.as_deref().and_then(parse).unwrap_or(system_accent);
                [self.accent.clone(), Some(solid(accent)), None, None]
            }
            Colors::Sets { accent, light, dark: night } => {
                let [mine, theirs, background] = if dark { night } else { light };
                [accent, mine, theirs, background].map(|color| Some(color.to_string()))
            }
        });
        look
    }

    /// The same choices in a ready-made theme.
    fn dressed(&self, name: &str, dark: bool, system_accent: (u8, u8, u8)) -> Appearance {
        let mut look = Appearance { preset: Some(name.to_string()), wallpaper: None, ..self.clone() };
        look.accent = None;
        look = look.worn(dark, system_accent);
        look.preset = look.preset.filter(|name| name != "System");
        look
    }

    /// The same choices with one colour changed. That is no ready-made theme
    /// any more, and has the other colours of the one it was.
    fn recolored(&self, dark: bool, system_accent: (u8, u8, u8), change: impl FnOnce(&mut Appearance)) -> Appearance {
        let before = self.worn(dark, system_accent);
        let mut look = before.clone();
        change(&mut look);
        // Except the one whose bubbles have the accent, whichever that is.
        if self.preset.as_deref() == Some(SOLID) && look.accent != before.accent {
            return look.worn(dark, system_accent);
        }
        look.preset = None;
        look
    }
}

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

/// The bubble that has all of an accent. White is what is written on it, so where
/// that would not read it is the accent that gives way.
fn solid(accent: (u8, u8, u8)) -> String {
    hex(readable(accent, (255, 255, 255)))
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

/// How much of the accent is in what is behind the conversation, as the style
/// sheet has it.
const TINT: f64 = 0.05;

/// Whether what is behind the conversation is the program's own: it goes with
/// the pattern, and gives way to a picture and to a colour chosen for it.
fn is_tinted(look: &Appearance) -> bool {
    look.wallpaper.is_none() && look.pattern != Pattern::None && look.background.as_deref().and_then(parse).is_none()
}

fn grounds(look: &Appearance, dark: bool, system_accent: (u8, u8, u8)) -> Grounds {
    let chosen = |color: &Option<String>| color.as_deref().and_then(parse);
    let accent = chosen(&look.accent).unwrap_or(system_accent);
    let window = if dark { (0x22, 0x22, 0x26) } else { (0xfa, 0xfa, 0xfb) };
    // A picture hides the colour.
    let ground = if look.wallpaper.is_some() { None } else { chosen(&look.background) };
    let window = if is_tinted(look) { mix(window, accent, TINT) } else { window };
    let mine = chosen(&look.bubble_mine).unwrap_or(mix(ground.unwrap_or(window), accent, 0.24));
    let theirs = chosen(&look.bubble_theirs).or(ground.map(card_on));
    let theirs = theirs.unwrap_or(if dark { mix(window, (255, 255, 255), 0.08) } else { (255, 255, 255) });
    Grounds { mine, theirs, behind: look.wallpaper.is_none().then(|| ground.unwrap_or(window)) }
}

/// Whether the time of a message, which is a little faint, does not read on a
/// bubble of this colour.
fn is_faint_on(color: (u8, u8, u8)) -> bool {
    // As the style sheet has it, and as `text_on` writes on that colour.
    let (text, share) = if lightness(color) > 0.6 { ((0, 0, 0), 0.75 * 0.87) } else { ((255, 255, 255), 0.75) };
    contrast(mix(color, text, share), color) < 4.5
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

/// Contrast that a sign needs to be made out. A text needs more.
const SIGN: f64 = 3.0;

/// The signs for how far a message got, on the user's own bubbles: how much of the
/// text's colour they have, and the colour of the one that says that it was
/// read. Both ticks look the same but for that, so the first are as faint as
/// they can be, and the other reads as a text does.
fn ticks(accent: (u8, u8, u8), on: (u8, u8, u8)) -> (f64, (u8, u8, u8)) {
    let (white, dark) = ((255, 255, 255), lightness(on) <= 0.6);
    let (ink, strength) = if dark { (white, 1.0) } else { ((0, 0, 0), 0.87) };
    let faint = (30..100).map(|share| f64::from(share) / 100.0).find(|share| contrast(mix(on, ink, share * strength), on) >= SIGN);
    // More than half white it is no accent any more, and all of it is the
    // easier to tell from the others.
    let washed = dark && contrast(white, on) >= 4.5 && contrast(mix(accent, white, 0.5), on) < 4.5;
    (faint.unwrap_or(1.0), if washed { white } else { readable(accent, on) })
}

/// What tells a message that was read from one that only arrived.
fn ticks_css(look: &Appearance, dark: bool, system_accent: (u8, u8, u8)) -> String {
    let accent = look.accent.as_deref().and_then(parse).unwrap_or(system_accent);
    let (share, read) = ticks(accent, grounds(look, dark, system_accent).mine);
    // On a picture they have a ground of their own, and so they do with a sticker,
    // but for one over the picture behind the conversation.
    let bubble = if look.wallpaper.is_some() { ".bubble.mine" } else { ".bubble.mine:not(.sticker)" };
    let stamp = format!("{bubble} .stamp:not(.media-pill)");
    format!("{stamp} image.dim-label {{ opacity: {share}; }}\n{stamp} image.accent {{ color: {}; }}\n", hex(read))
}

/// How round a bubble is while nothing is chosen.
pub const RADIUS: u32 = 16;
/// How much of the text's colour a chip has over the background it stands on.
const CHIP: f64 = 0.12;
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

/// How round the corners of a bubble are. Between two that belong together they
/// are less so, and the one at the last of them points at who sent it. What is
/// `drawn` outside of that one needs a corner to go on from.
pub fn corners(radius: u32, drawn: bool) -> String {
    let (joined, tail) = (radius.min(6), if drawn { 0 } else { radius.min(2) });
    // A picture lies a little inside, and its corners go along.
    let inner = |radius: u32| radius.saturating_sub(3);
    let mut out = format!(
        ".bubble {{ border-radius: {radius}px; }}\n\
         .bubble .media-tile, .bubble .media-album {{ border-radius: {}px; }}\n",
        inner(radius)
    );
    for (class, side) in [("theirs", "left"), ("mine", "right")] {
        let places = [
            (["middle", "last"], format!("border-top-{side}-radius"), joined),
            (["first", "middle"], format!("border-bottom-{side}-radius"), joined),
            (["single", "last"], format!("border-bottom-{side}-radius"), tail),
        ];
        for ([one, other], corner, radius) in places {
            out += &format!(
                ".bubble.{class}.{one}, .bubble.{class}.{other} {{ {corner}: {radius}px; }}\n\
                 .{class}.{one} .media-tile, .{class}.{one} .media-album, .{class}.{other} .media-tile, .{class}.{other} .media-album {{ {corner}: {}px; }}\n",
                inner(radius)
            );
        }
    }
    // In an album only the corners of all of it are round.
    out + ".bubble .media-album .media-tile { border-radius: 0; }\n"
}

/// What is behind the conversation while there is no picture, and what follows
/// from it. `tile` gives the address of the file with a pattern, drawn for a
/// dark ground or for a light one.
fn backdrop_css(look: &Appearance, dark: bool, system_accent: (u8, u8, u8), tile: impl Fn(Pattern, bool) -> Option<String>) -> String {
    let mut out = String::new();
    if dark {
        // There a shadow is not seen.
        out += ".bubble.theirs:not(.sticker) { box-shadow: 0 1px 1px alpha(black, 0.12), 0 0 0 1px alpha(white, 0.04); }\n";
    }
    let on = grounds(look, dark, system_accent);
    let Some(behind) = on.behind else { return out };
    if look.pattern == Pattern::None {
        // Unless a colour was chosen, which is set with the others.
        if look.background.as_deref().and_then(parse).is_none() {
            out += ".chat-background { background-color: @window_bg_color; }\n";
        }
        return out;
    }
    if let Some(uri) = tile(look.pattern, lightness(behind) <= 0.6) {
        let side = look.pattern.side();
        out += &format!(".chat-background {{ background-image: url(\"{uri}\"); background-size: {side}px {side}px; }}\n");
        // Some bubbles of the theme let what is behind them through, and no
        // line of the pattern may run through the words.
        for (class, chosen, fill) in [("mine", &look.bubble_mine, on.mine), ("theirs", &look.bubble_theirs, on.theirs)] {
            if chosen.as_deref().and_then(parse).is_none() {
                let fill = hex(fill);
                out += &format!(".bubble.{class}:not(.sticker) {{ background-color: {fill}; }}\n.tail.{class} {{ color: {fill}; }}\n");
            }
        }
    }
    if look.colors().iter().all(|color| color.and_then(parse).is_none()) {
        // The accent of the theme is for its own background.
        let [mine, theirs] = bubble_accents(look, dark, system_accent).map(hex);
        out += &format!("@define-color bubble_mine_accent {mine};\n@define-color bubble_theirs_accent {theirs};\n");
    }
    out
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
        out += &format!("{} {{ background-color: {fill}; color: {text}; }}\n.tail.{class} {{ color: {fill}; }}\n", bubble(class));
        if color.as_deref().and_then(parse).is_some_and(is_faint_on) {
            out += &format!(".bubble.{class} .stamp label.dim-label {{ opacity: 1; }}\n");
        }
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
        out += ".tail.sticker { opacity: 1; }\n";
    } else if let Some(ground) = background {
        let accent = look.accent.as_deref().and_then(parse).unwrap_or(system_accent);
        out += &format!(".bubble.sticker .accent {{ color: {}; }}\n", hex(readable(accent, ground)));
    }
    if let Some(color) = background {
        // What stands on the background itself (days, service lines, the
        // time under a sticker) takes a text that reads on it, whatever
        // the theme's own is.
        let light = lightness(color) > 0.6;
        let chip = mix(color, if light { (0, 0, 0) } else { (255, 255, 255) }, CHIP);
        out += &format!(
            ".chat-background {{ background-color: {}; color: {text}; }}\n\
             .chat-background .service-line, .bubble.sticker .bubble-footer {{ background-color: {}; color: {text}; }}\n",
            hex(color),
            hex(chip),
            text = text_on(color)
        );
    }
    if let Some(uri) = wallpaper {
        // The address goes inside a quoted string.
        let uri = uri.replace('\\', "\\\\").replace('"', "\\\"");
        out += &format!(
            ".chat-background {{ background-image: url(\"{uri}\"); background-size: cover; background-position: center; }}\n"
        );
        // Lines that stand on the picture get a ground of their own, and the
        // time of a sticker has that of its bubble.
        out += ".chat-background .service-line { background-color: @window_bg_color; color: @window_fg_color; }\n";
        out += ".bubble.sticker .bubble-footer { background-color: transparent; color: inherit; }\n";
    }
    if look.text_percent > 0 && look.text_percent != 100 {
        out += &format!(".bubble {{ font-size: {}%; }}\n", look.text_percent.clamp(70, 200));
    }
    if look.radius.is_some() || look.tails == Tails::Drawn {
        out += &corners(look.radius.unwrap_or(RADIUS).min(28), look.tails == Tails::Drawn);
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
    let look: Appearance = serde_json::from_str(&std::fs::read_to_string(file()).ok()?).ok()?;
    Some(look.settled(seen().1))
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

/// Whether the interface is dark right now, and the accent of the system.
fn seen() -> (bool, (u8, u8, u8)) {
    let manager = adw::StyleManager::default();
    (manager.is_dark(), system_accent(&manager))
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
                // A ready-made theme has other colours there.
                theme.show_again();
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
        let (dark, accent) = seen();
        let look = look.worn(dark, accent);
        let behind = backdrop_css(&look, dark, accent, backdrop::tile);
        let own = [css, sender_css, ticks_css].map(|sheet| sheet(&look, dark, accent)).concat();
        self.provider.load_from_string(&(own + &behind));
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    /// Whether the rows of the chat list are lower.
    pub fn is_compact(&self) -> bool {
        self.look.borrow().compact
    }

    /// How the bubbles of a conversation are made.
    pub fn manner(&self) -> Manner {
        let look = self.look.borrow();
        Manner { tails: look.tails == Tails::Drawn, times: look.time_always }
    }

    /// The choices with the colours that are on show.
    fn worn(&self) -> Appearance {
        let (dark, accent) = seen();
        self.look.borrow().worn(dark, accent)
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
                let value = get(&theme.worn()).clone();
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
            let (dark, accent) = seen();
            theme.change(|look| *look = look.recolored(dark, accent, |look| set(look, Some(color))));
            if !theme.filling.get() {
                shown();
            }
        });
        let (theme, shown) = (self.clone(), show.clone());
        reset.connect_clicked(move |_| {
            let (dark, accent) = seen();
            theme.change(|look| *look = look.recolored(dark, accent, |look| set(look, None)));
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
        let pattern = adw::ComboRow::new();
        pattern.set_title(tr("Pattern"));
        pattern.set_model(Some(&gtk::StringList::new(&[tr("No pattern"), tr("Dots"), tr("Doodles")])));
        let show_wallpaper: Rc<dyn Fn()> = {
            let (theme, row, clear, pattern) = (self.clone(), wallpaper.downgrade(), clear.downgrade(), pattern.downgrade());
            Rc::new(move || {
                let (Some(row), Some(clear), Some(pattern)) = (row.upgrade(), clear.upgrade(), pattern.upgrade()) else { return };
                let path = theme.look.borrow().wallpaper.clone();
                clear.set_visible(path.is_some());
                let name = path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
                row.set_subtitle(name.as_deref().unwrap_or(tr("None")));
                // The picture is over it.
                pattern.set_sensitive(path.is_none());
                pattern.set_subtitle(if path.is_some() { tr("Not used with a background picture") } else { "" });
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
        let theme = self.clone();
        pattern.connect_selected_notify(move |row| {
            let chosen = match row.selected() {
                0 => Pattern::None,
                1 => Pattern::Dots,
                _ => Pattern::Doodles,
            };
            theme.change(|look| look.pattern = chosen);
        });
        colors.add(&pattern);

        // Ready-made combinations.
        let presets = adw::PreferencesGroup::new();
        presets.set_title(tr("Ready-made themes"));
        let swatches = gtk::FlowBox::new();
        swatches.set_selection_mode(gtk::SelectionMode::None);
        swatches.set_max_children_per_line(4);
        swatches.set_min_children_per_line(3);
        swatches.set_homogeneous(true);
        for (name, preset) in &PRESETS {
            let button = gtk::Button::new();
            let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dot.set_size_request(36, 36);
            dot.set_halign(gtk::Align::Center);
            dot.add_css_class("theme-swatch");
            if let Colors::Sets { accent, .. } = preset {
                // Each swatch carries its own colour.
                let own = gtk::CssProvider::new();
                own.load_from_string(&format!(".theme-swatch {{ background-color: {accent}; }}"));
                #[allow(deprecated)]
                dot.style_context().add_provider(&own, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
            } else {
                dot.add_css_class(if matches!(preset, Colors::Solid) { "solid" } else { "system" });
            }
            content.append(&dot);
            let label = gtk::Label::new(Some(tr(name)));
            label.add_css_class("caption");
            content.append(&label);
            button.set_child(Some(&content));
            button.add_css_class("flat");
            let (theme, refresh, shown) = (self.clone(), refresh.clone(), show_wallpaper.clone());
            button.connect_clicked(move |_| {
                let (dark, accent) = seen();
                theme.change(|look| *look = look.dressed(name, dark, accent));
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
            theme.change(|look| look.radius = if value == RADIUS { None } else { Some(value) });
        });
        messages.add(&radius);
        let tails = adw::ComboRow::new();
        tails.set_title(tr("Bubble tails"));
        tails.set_model(Some(&gtk::StringList::new(&[tr("Corner"), tr("Drawn")])));
        let theme = self.clone();
        tails.connect_selected_notify(move |row| {
            let chosen = if row.selected() == 1 { Tails::Drawn } else { Tails::Corner };
            theme.change(|look| look.tails = chosen);
        });
        messages.add(&tails);
        let times = adw::SwitchRow::new();
        times.set_title(tr("Time on each message"));
        let theme = self.clone();
        times.connect_active_notify(move |row| {
            let chosen = row.is_active();
            theme.change(|look| look.time_always = chosen);
        });
        messages.add(&times);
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
            radius.set_value(look.radius.unwrap_or(RADIUS) as f64);
            tails.set_selected(match look.tails {
                Tails::Corner => 0,
                Tails::Drawn => 1,
            });
            times.set_active(look.time_always);
            pattern.set_selected(match look.pattern {
                Pattern::None => 0,
                Pattern::Dots => 1,
                Pattern::Doodles => 2,
            });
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

    /// The toolkit's own accent.
    const BLUE: (u8, u8, u8) = (0x35, 0x84, 0xe4);

    /// With that one.
    fn css(look: &Appearance, dark: bool) -> String {
        super::css(look, dark, BLUE)
    }

    /// What it is called, whether the interface is dark, the accent of the system
    /// and what is worn.
    type Worn = (String, bool, (u8, u8, u8), Appearance);

    /// Every ready-made theme as it is worn, in a dark interface and in a light
    /// one, with every accent the system may have.
    fn themes() -> Vec<Worn> {
        let mut all = Vec::new();
        for (name, _) in &PRESETS {
            for dark in [true, false] {
                for system in ACCENTS {
                    let look = Appearance::default().dressed(name, dark, system).worn(dark, system);
                    all.push((format!("{name}, dark {dark}, {}", hex(system)), dark, system, look));
                }
            }
        }
        all
    }

    /// The colour that a rule of a sheet sets.
    fn written(sheet: &str, rule: &str) -> Option<(u8, u8, u8)> {
        let from = sheet.rsplit(&format!("{rule} {{ ")).next().filter(|from| from.len() < sheet.len())?;
        parse(from.split("color: ").nth(1)?.split(';').next()?)
    }

    /// What `text_on` writes looks like on a colour, at this much of its
    /// strength.
    fn ink(on: (u8, u8, u8), strength: f64) -> (u8, u8, u8) {
        if text_on(on) == "#ffffff" { mix(on, (255, 255, 255), strength) } else { mix(on, (0, 0, 0), 0.87 * strength) }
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
    fn what_was_read_is_told_from_what_arrived() {
        // Both ticks are of the same shape, so it is their colour that says it.
        let apart = |accent, on, least: f64, of: &str| {
            let (share, read) = ticks(accent, on);
            let arrived = ink(on, share);
            assert!(contrast(read, arrived) >= least, "{of}: {} and {} on {}", hex(read), hex(arrived), hex(on));
            // One is seen as well as the other, as far as anything is there.
            assert!(share == 1.0 || contrast(arrived, on) >= SIGN, "{of}");
            assert!(contrast(read, on) >= 4.5, "{of}");
        };
        for (name, dark, system, look) in themes() {
            let (accent, on) = (look.accent.as_deref().and_then(parse).unwrap_or(system), grounds(&look, dark, system).mine);
            apart(accent, on, 1.45, &name);
            let sheet = ticks_css(&look, dark, system);
            let (share, read) = ticks(accent, on);
            let stamp = ".bubble.mine:not(.sticker) .stamp:not(.media-pill)";
            assert_eq!(written(&sheet, &format!("{stamp} image.accent")), Some(read), "{name}: {sheet}");
            assert!(sheet.contains(&format!("{stamp} image.dim-label {{ opacity: {share}; }}")), "{name}: {sheet}");
        }
        // Whatever colours somebody chooses.
        let level = |step: u8| step * 0x33;
        let all: Vec<_> = (0..216u8).map(|i| (level(i / 36), level(i / 6 % 6), level(i % 6))).collect();
        for on in &all {
            all.iter().for_each(|accent| apart(*accent, *on, 1.4, "chosen"));
        }
        // An accent that has to be nearly white is white, and any other keeps its
        // colour.
        let ocean = |dark| Appearance::default().dressed("Ocean", dark, BLUE);
        let read = |look: &Appearance, dark| ticks(look.accent.as_deref().and_then(parse).unwrap_or(BLUE), grounds(look, dark, BLUE).mine).1;
        assert_eq!(read(&ocean(true), true), (255, 255, 255));
        assert_eq!(read(&ocean(false), false), bubble_accents(&ocean(false), false, BLUE)[0]);
        let own = Appearance::default();
        assert_eq!([true, false].map(|dark| read(&own, dark)), [true, false].map(|dark| bubble_accents(&own, dark, BLUE)[0]));
        // Over a picture a sticker has a bubble as well.
        let look = Appearance { wallpaper: Some("/a.jpg".into()), ..own };
        assert!(ticks_css(&look, true, BLUE).starts_with(".bubble.mine .stamp:not(.media-pill) image.dim-label {"));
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
        // read on both bubbles. So they do on those of the theme, where nothing
        // was chosen and what is behind them has some of the accent.
        for (name, dark, system, look) in themes() {
            let sheet = super::css(&look, dark, system) + &backdrop_css(&look, dark, system, |_, _| None);
            let on = grounds(&look, dark, system);
            for (color, bubble) in [("bubble_mine_accent", on.mine), ("bubble_theirs_accent", on.theirs)] {
                let color = written(&sheet, color).unwrap_or_else(|| panic!("{name}: {sheet}"));
                assert!(contrast(color, bubble) >= 4.5, "{name}: {sheet}");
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
        for (name, dark, system, look) in themes().into_iter().filter(|(.., look)| look.background.is_some()) {
            let look = Appearance { bubble_mine: None, bubble_theirs: None, ..look };
            let sheet = super::css(&look, dark, system);
            assert!(contrast(on(&sheet).unwrap(), look.background.as_deref().and_then(parse).unwrap()) >= 4.5, "{name}: {sheet}");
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
        let written = |sheet: &str, rule: &str| {
            let from = sheet.split(&format!("{rule} {{ ")).nth(1)?;
            parse(from.split(": ").nth(1)?.split(';').next()?)
        };
        for (name, dark, system, look) in themes() {
            for wallpaper in [None, Some("/a.jpg".to_string())] {
                let look = Appearance { wallpaper: wallpaper.clone(), ..look.clone() };
                let sheet = sender_css(&look, dark, system);
                let on = grounds(&look, dark, system);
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
        // On the plain bubbles they are what they were chosen to be.
        for (dark, colors) in [(false, SENDERS[0]), (true, SENDERS[1])] {
            let sheet = sender_css(&Appearance::default(), dark, BLUE);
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
        // Where two bubbles meet, those of the picture or of the whole album
        // are smaller as well.
        for (class, side) in [("theirs", "left"), ("mine", "right")] {
            let rule = |place: &str, corner: &str, radius: u32| {
                let all = [".media-tile", ".media-album"].map(|what| format!(".{class}.{place} {what}"));
                let rule = of(20).lines().any(|line| {
                    all.iter().all(|one| line.contains(one)) && line.ends_with(&format!("{{ border-{corner}-{side}-radius: {radius}px; }}"))
                });
                assert!(rule, "{class} {place}: {}", of(20));
            };
            rule("middle", "top", 3);
            rule("last", "top", 3);
            rule("first", "bottom", 3);
            rule("middle", "bottom", 3);
            rule("last", "bottom", 0);
            rule("single", "bottom", 0);
        }
    }

    #[test]
    fn a_chosen_corner_keeps_the_groups_and_the_tail() {
        // The radius that a corner of a bubble has: of the last rule for it.
        let of = |sheet: &str, class: &str, place: &str, corner: &str| -> u32 {
            let own = format!(".bubble.{class}.{place}");
            let mut last = sheet.lines().filter(|line| {
                let (whom, what) = line.split_once(" { ").unwrap();
                whom.split(", ").any(|one| one == own || one == ".bubble") && (what.starts_with("border-radius") || what.starts_with(&format!("border-{corner}-radius")))
            });
            last.next_back().unwrap().split(": ").nth(1).unwrap().split("px").next().unwrap().parse().unwrap()
        };
        for (radius, joined, tail) in [(28, 6, 2), (16, 6, 2), (8, 6, 2), (4, 4, 2), (1, 1, 1), (0, 0, 0)] {
            let sheet = corners(radius, false);
            for (class, near, far) in [("theirs", "left", "right"), ("mine", "right", "left")] {
                let at = |place: &str| {
                    let corner = |edge: &str, side: &str| of(&sheet, class, place, &format!("{edge}-{side}"));
                    assert_eq!((corner("top", far), corner("bottom", far)), (radius, radius), "{class} {place}: {sheet}");
                    (corner("top", near), corner("bottom", near))
                };
                assert_eq!(at("single"), (radius, tail));
                assert_eq!(at("first"), (radius, joined));
                assert_eq!(at("middle"), (joined, joined));
                assert_eq!(at("last"), (joined, tail));
            }
        }
        // A tail that is drawn goes on from a corner without any roundness.
        let drawn = corners(16, true);
        assert_eq!((of(&drawn, "mine", "last", "bottom-right"), of(&drawn, "mine", "first", "bottom-right")), (0, 6));
        // Choosing either is enough for the sheet to have them.
        for look in [
            Appearance { radius: Some(8), ..Appearance::default() },
            Appearance { tails: Tails::Drawn, ..Appearance::default() },
            Appearance { radius: Some(8), tails: Tails::Drawn, ..Appearance::default() },
        ] {
            assert_eq!(css(&look, true), corners(look.radius.unwrap_or(16), look.tails == Tails::Drawn));
        }
    }

    #[test]
    fn a_ready_made_theme_follows_light_and_dark() {
        let ocean = Appearance { radius: Some(8), wallpaper: Some("/a.jpg".into()), ..Appearance::default() }.dressed("Ocean", false, BLUE);
        assert_eq!((ocean.preset.as_deref(), ocean.radius, &ocean.wallpaper), (Some("Ocean"), Some(8), &None));
        assert_eq!(ocean.colors(), ["#1c71d8", "#d0e3fa", "#ffffff", "#e8f0fa"].map(Some));
        assert_eq!(ocean.worn(true, BLUE).colors(), ["#1c71d8", "#1a5fb4", "#263a52", "#101a26"].map(Some));
        assert_eq!(ocean.worn(true, BLUE).worn(false, BLUE).colors(), ocean.colors());
        // Those of the system are no theme.
        let system = ocean.dressed("System", true, BLUE);
        assert_eq!((system.preset.as_deref(), system.colors()), (None, [None; 4]));
    }

    #[test]
    fn a_colour_that_is_picked_leaves_the_theme() {
        let ocean = Appearance::default().dressed("Ocean", false, BLUE);
        // The others are those that were on show, in the dark here.
        let look = ocean.recolored(true, BLUE, |look| look.bubble_theirs = Some("#445566".into()));
        assert_eq!((look.preset.as_deref(), look.colors()), (None, ["#1c71d8", "#1a5fb4", "#445566", "#101a26"].map(Some)));
        // Also one that goes back to the default.
        let look = ocean.recolored(false, BLUE, |look| look.background = None);
        assert_eq!((look.preset.as_deref(), look.colors()[3]), (None, None));
        // Without a theme only that one changes.
        let look = Appearance::default().recolored(false, BLUE, |look| look.accent = Some("#112233".into()));
        assert_eq!(look, Appearance { accent: Some("#112233".into()), ..Appearance::default() });
    }

    #[test]
    fn own_bubbles_can_have_the_whole_accent() {
        let solid = Appearance { accent: Some("#112233".into()), ..Appearance::default() }.dressed("Solid", false, BLUE);
        // It is that of the system, or a little less of it for white to read.
        assert_eq!((solid.preset.as_deref(), solid.colors()), (Some("Solid"), [None, Some("#3077cd"), None, None]));
        assert_eq!(solid.worn(true, (0x91, 0x41, 0xac)).bubble_mine.as_deref(), Some("#9141ac"));
        for (name, dark, system, look) in themes().into_iter().filter(|(name, ..)| name.starts_with("Solid")) {
            assert_eq!(text_on(look.bubble_mine.as_deref().and_then(parse).unwrap()), "#ffffff", "{name}, {system:?}");
            assert!(super::css(&look, dark, system).contains("color: #ffffff; }"), "{name}");
        }
        // Another accent goes on with it, and any other colour does not.
        let pink = solid.recolored(false, BLUE, |look| look.accent = Some("#a51d2d".into()));
        assert_eq!((pink.preset.as_deref(), pink.bubble_mine.as_deref()), (Some("Solid"), Some("#a51d2d")));
        assert_eq!(pink.recolored(false, BLUE, |look| look.accent = None), solid);
        let look = solid.recolored(false, BLUE, |look| look.bubble_theirs = Some("#445566".into()));
        assert_eq!((look.preset.as_deref(), look.bubble_mine.as_deref()), (None, Some("#3077cd")));
    }

    #[test]
    fn a_theme_is_known_by_its_colours() {
        let read = |text: &str| serde_json::from_str::<Appearance>(text).unwrap().settled(BLUE);
        let of = |name: &str, [accent, mine, theirs, background]: [&str; 4]| {
            read(&format!(
                r#"{{"preset":{name},"accent":"{accent}","bubble_mine":"{mine}","bubble_theirs":"{theirs}","background":"{background}"}}"#
            ))
        };
        let forest = ["#26a269", "#1f7a4f", "#24382d", "#0f1a14"];
        // As a version wrote it that had no names, and the one that had other
        // colours then.
        assert_eq!(of("null", forest).preset.as_deref(), Some("Forest"));
        assert_eq!(of("null", OLD_ROSE).preset.as_deref(), Some("Rose"));
        // The name of another one was left there by who does not know of it.
        assert_eq!(of(r#""Ocean""#, forest).preset.as_deref(), Some("Forest"));
        let [accent, mine, theirs, _] = forest;
        assert_eq!(of(r#""Forest""#, [accent, mine, theirs, "#123456"]).preset, None);
        assert_eq!(read(r#"{"preset":"Ocean"}"#).preset, None);
        // What the version after this one may have stays as it is.
        let later = of(r#""Aurora""#, ["#111111", "#222222", "#333333", "#444444"]);
        assert_eq!(later.preset.as_deref(), Some("Aurora"));
        assert_eq!(later.worn(true, BLUE), later);
        // An own bubble that was changed there has not the accent any more.
        let solid = |accent: &str, mine: &str| {
            read(&format!(r#"{{"preset":"Solid","accent":{accent},"bubble_mine":"{mine}"}}"#)).preset
        };
        assert_eq!(solid(r##""#a51d2d""##, "#a51d2d").as_deref(), Some("Solid"));
        assert_eq!(solid("null", "#3077cd").as_deref(), Some("Solid"));
        assert_eq!(solid(r##""#a51d2d""##, "#112233"), None);
        // Nor has it that of the system, though none is chosen. That one may have
        // changed since, and may be one that is not known here.
        let red = r##"{"preset":"Solid","bubble_mine":"#c01c28"}"##;
        assert_eq!((read(red).preset, read(red).worn(false, BLUE).bubble_mine.as_deref()), (None, Some("#c01c28")));
        for accent in ACCENTS {
            assert_eq!(solid("null", &super::solid(accent)).as_deref(), Some("Solid"));
        }
        let own = (0x3d, 0xae, 0xe9);
        let look = Appearance::default().dressed("Solid", false, own);
        assert_eq!((look.clone().settled(own).preset.as_deref(), look.settled(BLUE).preset), (Some("Solid"), None));
        // Every one of them is known again as it was saved.
        for (name, _) in &PRESETS {
            for dark in [true, false] {
                let look = Appearance::default().dressed(name, dark, BLUE);
                let text = serde_json::to_string(&look).unwrap();
                assert_eq!(serde_json::from_str::<Appearance>(&text).unwrap().settled(BLUE), look, "{name}");
            }
        }
    }

    #[test]
    fn what_is_behind_a_conversation_goes_with_the_choices() {
        let tile = |pattern: Pattern, on_dark: bool| Some(format!("file:///{pattern:?}-{on_dark}"));
        let of = |look: &Appearance, dark| backdrop_css(look, dark, BLUE, tile);
        let own = Appearance::default();
        assert!(of(&own, false).contains(".chat-background { background-image: url(\"file:///Dots-false\"); background-size: 22px 22px; }"));
        assert!(of(&own, true).contains("url(\"file:///Dots-true\")"));
        let doodles = Appearance { pattern: Pattern::Doodles, ..own.clone() };
        assert!(of(&doodles, true).contains("url(\"file:///Doodles-true\"); background-size: 240px 240px;"));
        // Without a pattern it is the window again, and without a colour of
        // its own.
        let none = Appearance { pattern: Pattern::None, ..own.clone() };
        assert_eq!(of(&none, false), ".chat-background { background-color: @window_bg_color; }\n");
        // A picture takes the place of both.
        let picture = Appearance { wallpaper: Some("/a.jpg".into()), ..doodles.clone() };
        assert_eq!(of(&picture, false), "");
        // A colour that was chosen stays as it is, and the pattern is drawn for
        // that and not for the interface.
        let dark_ground = Appearance { background: Some("#101a26".into()), ..own.clone() };
        assert!(of(&dark_ground, false).starts_with(".chat-background { background-image: url(\"file:///Dots-true\"); background-size: 22px 22px; }\n"));
        assert!(!of(&dark_ground, false).contains(".chat-background { background-color"));
        // It does not run through the words: over it every bubble is filled,
        // with the colour it has without it.
        for dark in [false, true] {
            let (sheet, on) = (of(&own, dark), grounds(&own, dark, BLUE));
            for (class, fill) in [("mine", on.mine), ("theirs", on.theirs)] {
                assert_eq!(written(&sheet, &format!(".bubble.{class}:not(.sticker)")), Some(fill), "{sheet}");
                assert_eq!(written(&sheet, &format!(".tail.{class}")), Some(fill), "{sheet}");
            }
        }
        let filled = Appearance { bubble_mine: Some("#112233".into()), ..own.clone() };
        assert!(!of(&filled, true).contains(".bubble.mine") && of(&filled, true).contains(".bubble.theirs:not(.sticker) { background-color"));
        assert_eq!(of(&Appearance { pattern: Pattern::None, ..dark_ground.clone() }, false), "");
        assert_eq!(grounds(&dark_ground, false, BLUE).behind, Some((0x10, 0x1a, 0x26)));
        assert_ne!(grounds(&own, false, BLUE).behind, grounds(&none, false, BLUE).behind);
        // Where the file could not be written there is none.
        assert!(!backdrop_css(&own, false, BLUE, |_, _| None).contains("background-image"));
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
        // Lines on it, and the time of a sticker, have a shade of it.
        assert!(sheet.contains(".service-line, .bubble.sticker .bubble-footer { background-color: #e0d8da; color: rgba(0, 0, 0, 0.87); }"), "{sheet}");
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
        for (name, dark, system, look) in themes() {
            let sheet = super::css(&look, dark, system);
            let on = grounds(&look, dark, system);
            if look.background.is_some() {
                let ground = on.behind.unwrap();
                assert!(sheet.contains(&format!(".chat-background {{ background-color: {}; color: {}; }}", hex(ground), text_on(ground))), "{name}: {sheet}");
                assert!(contrast(ink(ground, 1.0), ground) >= 4.5, "{name}");
                // The day has a chip there, which is a little nearer to it.
                let chip = written(&sheet, ".chat-background .service-line, .bubble.sticker .bubble-footer").unwrap();
                assert!(contrast(ink(ground, 1.0), chip) >= 4.5, "{name}: {sheet}");
            }
            for (class, color, ground) in [("mine", &look.bubble_mine, on.mine), ("theirs", &look.bubble_theirs, on.theirs)] {
                if color.is_none() {
                    continue;
                }
                assert!(sheet.contains(&format!(".bubble.{class}:not(.sticker) {{ background-color: {}; color: {}; }}", hex(ground), text_on(ground))), "{name}: {sheet}");
                assert!(contrast(ink(ground, 1.0), ground) >= 4.5, "{name}, {class}");
                // The time is a little faint, but where that would not read.
                let full = sheet.contains(&format!(".bubble.{class} .stamp label.dim-label {{ opacity: 1; }}"));
                assert!(contrast(ink(ground, if full { 1.0 } else { 0.75 }), ground) >= 4.5, "{name}, {class}: {sheet}");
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
        let look: Appearance = serde_json::from_str(r#"{"radius":8,"tails":"wavy","time_always":"often","pattern":"stripes"}"#).unwrap();
        assert_eq!(look, Appearance { radius: Some(8), ..Appearance::default() });
        let look: Appearance = serde_json::from_str(r#"{"tails":"drawn","time_always":true,"pattern":"none"}"#).unwrap();
        assert_eq!((look.tails, look.time_always, look.pattern), (Tails::Drawn, true, Pattern::None));
        let text = serde_json::to_string(&look).unwrap();
        assert!(text.contains(r#""tails":"drawn","time_always":true"#) && text.contains(r#""pattern":"none""#), "{text}");
    }

    #[test]
    fn what_another_interface_saved_is_written_back() {
        let look: Appearance = serde_json::from_str(r#"{"radius":8,"grain":"fine","edges":{"soft":true}}"#).unwrap();
        assert_eq!(look.radius, Some(8));
        let text = serde_json::to_string(&Appearance { radius: None, ..look }).unwrap();
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!((back["grain"].as_str(), back["edges"]["soft"].as_bool()), (Some("fine"), Some(true)));
        assert!(back["radius"].is_null());
    }
}
