//! The look the user chose: light or dark, accent colour, bubble colours,
//! chat background, text size. Kept in the user's configuration directory
//! and applied at once, on top of the application's own style sheet.
//!
//! Everything left unset follows the system: its light or dark preference
//! and, where the toolkit knows it, its accent colour.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde::{Deserialize, Serialize};
use confluence_core::paths;

use crate::i18n::tr;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    #[default]
    System,
    Light,
    Dark,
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

/// The style sheet for a set of choices. `dark` is whether the interface is
/// dark right now: the accent used for text has to stand out against it.
pub fn css(look: &Appearance, dark: bool) -> String {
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
                    // A shade apart from the background, as cards are.
                    let card = mix(ground, (255, 255, 255), if lightness(ground) > 0.6 { 0.6 } else { 0.1 });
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
        out += &format!(".bubble {{ border-radius: {}px; }}\n", radius.min(28));
    }
    out
}

fn file() -> PathBuf {
    paths::config_dir().join("appearance.json")
}

pub struct Theme {
    look: RefCell<Appearance>,
    provider: gtk::CssProvider,
    /// Set while the dialog's controls are being filled in by the program,
    /// so that is not taken for the user changing them.
    filling: Cell<bool>,
}

impl Theme {
    /// Reads the saved choices and applies them.
    pub fn load() -> Rc<Theme> {
        let look = std::fs::read_to_string(file())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let theme = Rc::new(Theme { look: RefCell::new(look), provider: gtk::CssProvider::new(), filling: Cell::new(false) });
        if let Some(display) = gdk::Display::default() {
            // Above the application's own style sheet.
            gtk::style_context_add_provider_for_display(&display, &theme.provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        }
        // The accent used for text depends on light or dark.
        let weak = Rc::downgrade(&theme);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(theme) = weak.upgrade() {
                theme.apply();
            }
        });
        theme.apply();
        theme
    }

    fn apply(&self) {
        let look = self.look.borrow();
        let manager = adw::StyleManager::default();
        manager.set_color_scheme(match look.scheme {
            Scheme::System => adw::ColorScheme::Default,
            Scheme::Light => adw::ColorScheme::ForceLight,
            Scheme::Dark => adw::ColorScheme::ForceDark,
        });
        self.provider.load_from_string(&css(&look, manager.is_dark()));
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
            .and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(&*self.look.borrow()).unwrap_or_default()));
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
            let (theme, row, button, reset, subtitle) = (self.clone(), row.clone(), button.clone(), reset.clone(), subtitle.to_string());
            Rc::new(move || {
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
            let c = b.rgba();
            let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            theme.change(|look| set(look, Some(hex((to(c.red()), to(c.green()), to(c.blue()))))));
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

    pub fn show_dialog(self: &Rc<Self>, parent: &impl IsA<gtk::Widget>) {
        let dialog = adw::PreferencesDialog::new();
        dialog.set_title(tr("Appearance"));
        let page = adw::PreferencesPage::new();

        // Light or dark.
        let scheme_group = adw::PreferencesGroup::new();
        scheme_group.set_title(tr("Theme"));
        let scheme = adw::ComboRow::new();
        scheme.set_title(tr("Light or dark"));
        scheme.set_model(Some(&gtk::StringList::new(&[tr("Follow the system"), tr("Light"), tr("Dark")])));
        scheme.set_selected(match self.look.borrow().scheme {
            Scheme::System => 0,
            Scheme::Light => 1,
            Scheme::Dark => 2,
        });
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
            let (theme, row, clear) = (self.clone(), wallpaper.clone(), clear.clone());
            Rc::new(move || {
                let path = theme.look.borrow().wallpaper.clone();
                clear.set_visible(path.is_some());
                let name = path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
                row.set_subtitle(name.as_deref().unwrap_or(tr("None")));
            })
        };
        show_wallpaper();
        let (theme, shown, anchor) = (self.clone(), show_wallpaper.clone(), dialog.clone());
        choose.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(tr("Pictures")));
            filter.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let picker = gtk::FileDialog::new();
            picker.set_filters(Some(&filters));
            let window = anchor.root().and_downcast::<gtk::Window>();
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
        text.set_subtitle("%");
        let current = self.look.borrow().text_percent;
        text.set_value(if current == 0 { 100.0 } else { current as f64 });
        let theme = self.clone();
        text.connect_value_notify(move |row| {
            let value = row.value().round() as u32;
            theme.change(|look| look.text_percent = if value == 100 { 0 } else { value });
        });
        messages.add(&text);
        let radius = adw::SpinRow::with_range(0.0, 28.0, 1.0);
        radius.set_title(tr("Bubble corners"));
        radius.set_value(self.look.borrow().radius.unwrap_or(16) as f64);
        let theme = self.clone();
        radius.connect_value_notify(move |row| {
            let value = row.value().round() as u32;
            theme.change(|look| look.radius = if value == 16 { None } else { Some(value) });
        });
        messages.add(&radius);

        page.add(&scheme_group);
        page.add(&presets);
        page.add(&colors);
        page.add(&messages);
        dialog.add(&page);
        dialog.present(Some(parent));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_add_no_rules() {
        assert_eq!(css(&Appearance::default(), true), "");
        assert_eq!(css(&Appearance { text_percent: 100, ..Appearance::default() }, false), "");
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
}
