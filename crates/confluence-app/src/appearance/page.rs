//! The page of the settings about the look. A few messages stay on top of it:
//! what is chosen is seen on them at once.

use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{cairo, gio, glib};
use confluence_core::model::*;

use super::{Appearance, MOST_DIM, Manner, PRESETS, RADIUS, Scheme, Tails, Theme, grounds, seen};
use crate::backdrop::Pattern;
use crate::bubbles;
use crate::fit::{Lies, Wrap};
use crate::i18n::tr;
use crate::senders::Place;

/// Height of the messages on top.
const HEIGHT: i32 = 180;
/// Size of a ready-made theme, which is a small conversation.
const MINI: (i32, i32) = (72, 96);

/// What depends on another choice and cannot be used without it: whether it can,
/// and why not.
fn dims(look: &Appearance) -> (bool, &'static str) {
    if look.wallpaper.is_some() { (true, "") } else { (false, tr("Needs a background picture")) }
}

/// The same for what a picture is over.
fn patterns(look: &Appearance) -> (bool, &'static str) {
    if look.wallpaper.is_none() { (true, "") } else { (false, tr("Not used with a background picture")) }
}

/// The messages on top, and with what they were made.
struct Preview {
    root: gtk::ScrolledWindow,
    column: gtk::Box,
    made: Cell<Option<Manner>>,
}

impl Preview {
    fn new() -> Rc<Preview> {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
        column.set_margin_top(6);
        column.set_margin_bottom(6);
        column.set_margin_start(8);
        column.set_margin_end(8);
        // It is as high whatever is in it. Of a larger text it is the end that is
        // seen, as in a conversation.
        let root = gtk::ScrolledWindow::new();
        root.set_policy(gtk::PolicyType::Never, gtk::PolicyType::External);
        root.set_min_content_height(HEIGHT);
        root.set_max_content_height(HEIGHT);
        // The least height of a row is that with all the room there is, too little
        // where the text of a quote goes on in another line.
        let view = gtk::Viewport::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        view.set_vscroll_policy(gtk::ScrollablePolicy::Natural);
        view.set_child(Some(&column));
        root.set_child(Some(&view));
        root.set_overflow(gtk::Overflow::Hidden);
        root.vadjustment().connect_changed(|at| {
            // While it is laid out it goes nowhere.
            let at = at.clone();
            glib::idle_add_local_once(move || at.set_value(at.upper()));
        });
        root.set_can_target(false);
        root.set_can_focus(false);
        for class in ["chat-background", "look-preview"] {
            root.add_css_class(class);
        }
        Rc::new(Preview { root, column, made: Cell::new(None) })
    }

    /// Colours and sizes come with the style sheet, and the rest is made again.
    fn show(&self, manner: Manner) {
        if self.made.replace(Some(manner)) == Some(manner) {
            return;
        }
        while let Some(child) = self.column.first_child() {
            self.column.remove(&child);
        }
        let day = gtk::Label::new(Some(tr("Today")));
        day.set_halign(gtk::Align::Center);
        for class in ["service-line", "caption"] {
            day.add_css_class(class);
        }
        self.column.append(&day);

        let ts = glib::DateTime::now_local()
            .and_then(|now| glib::DateTime::from_local(now.year(), now.month(), now.day_of_month(), 12, 30, 0.0))
            .map_or(0, |at| at.to_unix() * 1000);
        let said = |body: &str| Content::Text { body: body.to_string() };
        let theirs = |content| Message { sender: "ana".into(), sender_name: "Ana".into(), ts, content, ..Default::default() };
        let mine = |content| Message { outgoing: true, status: Delivery::Read, ts, content, ..Default::default() };
        let asked = mine(said(tr("Are you coming on Saturday?")));
        let answer = bubbles::sample(&theirs(said(tr("Yes! What should I bring?"))), Some(&asked), Place::First, manner);
        answer.set_halign(gtk::Align::Start);
        self.column.append(&answer);
        let waveform = (0..40).map(|at| (45.0 + 35.0 * (f64::from(at) * 0.9).sin() * (f64::from(at) * 0.23).cos()) as u8).collect();
        let voice = Media { kind: MediaKind::Voice, duration_ms: Some(7000), waveform, ..Default::default() };
        let heard = bubbles::sample(&theirs(Content::Media(voice)), None, Place::Last, manner);
        let cake = bubbles::sample(&mine(said(tr("Cake!"))), None, Place::Single, manner);
        // Side by side, with fewer bars where there is less room, for as long as
        // both of them fit.
        let last = Wrap::with_lines(8, 4, Lies::Apart);
        last.first_yields();
        last.append(&heard);
        last.append(&cake);
        self.column.append(&last);
    }
}

fn rounded(cr: &cairo::Context, (x, y, width, height): (f64, f64, f64, f64), radius: f64) {
    cr.new_sub_path();
    cr.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    cr.arc(x + width - radius, y + height - radius, radius, 0.0, FRAC_PI_2);
    cr.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
    cr.arc(x + radius, y + radius, radius, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

/// A ready-made theme as a conversation in small: what is behind it, a bubble of
/// somebody and one of the user.
fn draw_theme(cr: &cairo::Context, look: &Appearance, dark: bool, system_accent: (u8, u8, u8), width: f64, height: f64) {
    let on = grounds(look, dark, system_accent);
    let fill = |(r, g, b): (u8, u8, u8), place, radius| {
        cr.set_source_rgb(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
        rounded(cr, place, radius);
        let _ = cr.fill();
    };
    fill(on.behind.unwrap_or(on.theirs), (0.0, 0.0, width, height), 12.0);
    fill(on.theirs, (8.0, 14.0, 40.0, 24.0), 8.0);
    fill(on.mine, (width - 48.0, 46.0, 40.0, 24.0), 8.0);
}

/// Something to choose along a line, with a mark where it is by itself.
struct Scale {
    row: adw::PreferencesRow,
    note: gtk::Label,
    scale: gtk::Scale,
}

impl Scale {
    fn new(title: &str, to: (f64, f64, f64), mark: Option<(f64, &str)>, says: fn(f64) -> String) -> Scale {
        let (from, to, step) = to;
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, from, to, step);
        scale.set_draw_value(true);
        scale.set_value_pos(gtk::PositionType::Right);
        // It says what is chosen there, which is a whole step.
        scale.set_format_value_func(move |_, value| says((value / step).round() * step));
        // One is pulled to it from close by.
        if let Some((at, text)) = mark {
            scale.add_mark(at, gtk::PositionType::Bottom, Some(text));
        }
        // The wheel goes on with the page, instead of changing what lies there.
        let turns: Vec<_> = scale.observe_controllers().iter::<glib::Object>().flatten().filter_map(|one| one.downcast::<gtk::EventControllerScroll>().ok()).collect();
        for one in &turns {
            scale.remove_controller(one);
        }
        scale.set_hexpand(true);
        scale.update_property(&[gtk::accessible::Property::Label(title)]);
        let name = gtk::Label::new(Some(title));
        name.set_xalign(0.0);
        name.set_wrap(true);
        name.add_css_class("title");
        let note = gtk::Label::new(None);
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.add_css_class("subtitle");
        note.set_visible(false);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.add_css_class("scale-row");
        column.append(&name);
        column.append(&note);
        column.append(&scale);
        let row = adw::PreferencesRow::new();
        row.set_title(title);
        row.set_activatable(false);
        // The keys go to the scale at once.
        row.set_focusable(false);
        row.set_child(Some(&column));
        Scale { row, note, scale }
    }

    /// Greys it, and says why.
    fn allow(&self, (can, why): (bool, &str)) {
        self.row.set_sensitive(can);
        self.note.set_text(why);
        self.note.set_visible(!why.is_empty());
    }

    /// Tells `theme` of what is chosen. A scale stops between its steps too.
    fn on_choice(&self, theme: &Rc<Theme>, change: fn(&mut Appearance, u32)) {
        let theme = Rc::downgrade(theme);
        let last = Cell::new(self.scale.value().round() as u32);
        let step = self.scale.adjustment().step_increment();
        self.scale.connect_value_changed(move |scale| {
            let at = ((scale.value() / step).round() * step) as u32;
            if last.replace(at) != at
                && let Some(theme) = theme.upgrade()
            {
                theme.change(|look| change(look, at));
            }
        });
    }
}

impl Theme {
    /// The three schemes, side by side.
    fn scheme_row(self: &Rc<Self>) -> (adw::ActionRow, [(gtk::ToggleButton, Scheme); 3]) {
        let row = adw::ActionRow::new();
        row.set_title(tr("Light or dark"));
        let linked = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        linked.set_valign(gtk::Align::Center);
        linked.add_css_class("linked");
        linked.add_css_class("schemes");
        let mut first: Option<gtk::ToggleButton> = None;
        let buttons = [
            ("computer-symbolic", tr("Follow the system"), Scheme::System),
            ("weather-clear-symbolic", tr("Light"), Scheme::Light),
            ("weather-clear-night-symbolic", tr("Dark"), Scheme::Dark),
        ]
        .map(|(icon, says, scheme)| {
            let button = gtk::ToggleButton::new();
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(says));
            button.set_group(first.as_ref());
            first.get_or_insert(button.clone());
            let theme = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if let Some(theme) = theme.upgrade().filter(|_| button.is_active()) {
                    theme.change(|look| look.scheme = scheme);
                }
            });
            linked.append(&button);
            (button, scheme)
        });
        row.add_suffix(&linked);
        (row, buttons)
    }

    /// The ready-made themes in a row, and what marks the one that is worn.
    fn themes(self: &Rc<Self>) -> (gtk::ScrolledWindow, Rc<dyn Fn()>) {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        // The bar goes there, under the names.
        row.set_margin_bottom(8);
        let mut all = Vec::new();
        for (name, _) in &PRESETS {
            let drawn = gtk::DrawingArea::new();
            drawn.set_content_width(MINI.0);
            drawn.set_content_height(MINI.1);
            drawn.add_css_class("mini-chat");
            drawn.set_draw_func(|drawn, cr, width, height| {
                let name = drawn.widget_name();
                let (dark, accent) = seen();
                let look = Appearance::default().dressed(&name, dark, accent).worn(dark, accent);
                draw_theme(cr, &look, dark, accent, width.into(), height.into());
            });
            drawn.set_widget_name(name);
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.set_halign(gtk::Align::End);
            check.set_valign(gtk::Align::End);
            check.add_css_class("mini-check");
            let over = gtk::Overlay::new();
            over.set_child(Some(&drawn));
            over.add_overlay(&check);
            over.set_halign(gtk::Align::Center);
            let label = gtk::Label::new(Some(tr(name)));
            label.add_css_class("caption");
            let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
            content.append(&over);
            content.append(&label);
            let button = gtk::ToggleButton::new();
            button.set_child(Some(&content));
            button.add_css_class("flat");
            button.add_css_class("theme-mini");
            let theme = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                let Some(theme) = theme.upgrade() else { return };
                let (dark, accent) = seen();
                // Also when it was the one already: a touch takes no mark away.
                theme.choose(|look| *look = look.dressed(name, dark, accent));
            });
            row.append(&button);
            all.push((*name, button, drawn, check));
        }
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        scroll.set_child(Some(&row));
        let theme = Rc::downgrade(self);
        let all = Rc::new(all);
        let shown: Rc<dyn Fn()> = Rc::new(move || {
            let Some(theme) = theme.upgrade() else { return };
            let look = theme.look.borrow().clone();
            for (name, button, drawn, check) in all.iter() {
                let worn = look.theme_name() == Some(*name);
                button.set_active(worn);
                check.set_visible(worn);
                // It has other colours in the dark.
                drawn.queue_draw();
            }
        });
        (scroll, shown)
    }

    /// The page with all of it. It follows the choices for as long as it is
    /// there.
    pub fn page(self: &Rc<Self>) -> gtk::Box {
        let page = adw::PreferencesPage::new();
        page.set_title(tr("Appearance"));
        page.set_icon_name(Some("applications-graphics-symbolic"));
        page.set_vexpand(true);
        let preview = Preview::new();
        // As wide as what is under it.
        let over = gtk::Box::new(gtk::Orientation::Vertical, 0);
        over.add_css_class("over-look");
        over.append(&preview.root);
        let clamp = adw::Clamp::new();
        clamp.set_child(Some(&over));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&clamp);
        root.append(&page);

        // Light or dark.
        let scheme_group = adw::PreferencesGroup::new();
        scheme_group.set_title(tr("Theme"));
        let (scheme, schemes) = self.scheme_row();
        scheme_group.add(&scheme);

        // Colours.
        let colors = adw::PreferencesGroup::new();
        colors.set_title(tr("Colours"));
        let rows = [
            self.color_row(tr("Accent colour"), tr("The system's"), 0, |l| &l.accent, |l, v| l.accent = v),
            self.color_row(tr("My bubbles"), tr("From the accent colour"), 1, |l| &l.bubble_mine, |l, v| l.bubble_mine = v),
            self.color_row(tr("Bubbles I receive"), tr("From the theme"), 2, |l| &l.bubble_theirs, |l, v| l.bubble_theirs = v),
            self.color_row(tr("Chat background"), tr("From the theme"), 3, |l| &l.background, |l, v| l.background = v),
        ];
        let show_colors: Vec<Rc<dyn Fn()>> = rows.iter().map(|(_, show)| show.clone()).collect();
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
        let (theme, anchor) = (Rc::downgrade(self), page.downgrade());
        choose.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(tr("Pictures")));
            filter.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let picker = gtk::FileDialog::new();
            picker.set_filters(Some(&filters));
            let window = anchor.upgrade().and_then(|page| page.root()).and_downcast::<gtk::Window>();
            let theme = theme.clone();
            picker.open(window.as_ref(), gio::Cancellable::NONE, move |result| {
                let path = result.ok().and_then(|f| f.path());
                if let Some((theme, path)) = theme.upgrade().zip(path) {
                    theme.choose(|look| look.wallpaper = Some(path.to_string_lossy().into_owned()));
                }
            });
        });
        let theme = Rc::downgrade(self);
        clear.connect_clicked(move |_| {
            if let Some(theme) = theme.upgrade() {
                theme.choose(|look| look.wallpaper = None);
            }
        });
        colors.add(&wallpaper);
        let percent = |value: f64| format!("{} %", value.round());
        let dim = Scale::new(tr("Dim the picture"), (0.0, MOST_DIM.into(), 5.0), None, percent);
        dim.on_choice(self, |look, value| look.dim = value);
        colors.add(&dim.row);
        let pattern = adw::ComboRow::new();
        pattern.set_title(tr("Pattern"));
        pattern.set_model(Some(&gtk::StringList::new(&[tr("No pattern"), tr("Dots"), tr("Doodles")])));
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
        let (themes, show_themes) = self.themes();
        presets.add(&themes);

        // Messages.
        let messages = adw::PreferencesGroup::new();
        messages.set_title(tr("Messages"));
        let text = Scale::new(tr("Text size"), (70.0, 200.0, 5.0), Some((100.0, "100 %")), percent);
        text.on_choice(self, |look, value| look.text_percent = if value == 100 { 0 } else { value });
        messages.add(&text.row);
        let usual = RADIUS.to_string();
        let radius = Scale::new(tr("Bubble corners"), (0.0, 28.0, 1.0), Some((RADIUS.into(), &usual)), |value| value.round().to_string());
        radius.on_choice(self, |look, value| look.radius = (value != RADIUS).then_some(value));
        messages.add(&radius.row);
        let tails = adw::ComboRow::new();
        tails.set_title(tr("Bubble tails"));
        tails.set_model(Some(&gtk::StringList::new(&[tr("Corner"), tr("Drawn")])));
        let theme = self.clone();
        tails.connect_selected_notify(move |row| {
            let chosen = if row.selected() == 1 { Tails::Drawn } else { Tails::Corner };
            theme.choose(|look| look.tails = chosen);
        });
        messages.add(&tails);
        let times = adw::SwitchRow::new();
        times.set_title(tr("Time on each message"));
        let theme = self.clone();
        times.connect_active_notify(move |row| {
            let chosen = row.is_active();
            theme.choose(|look| look.time_always = chosen);
        });
        messages.add(&times);
        let (chat_list, show_chat_list) = self.chat_list_group();
        let (motion, show_motion) = self.motion_group();
        let last = adw::PreferencesGroup::new();
        last.add(&self.restore_row());

        // The choices, in every control.
        let theme = self.clone();
        let made = preview.clone();
        let fill: Rc<dyn Fn()> = Rc::new(move || {
            let look = theme.look.borrow().clone();
            theme.filling.set(true);
            for (button, scheme) in &schemes {
                button.set_active(*scheme == look.scheme);
            }
            text.scale.set_value(if look.text_percent == 0 { 100.0 } else { look.text_percent.into() });
            radius.scale.set_value(look.radius.unwrap_or(RADIUS).into());
            tails.set_selected(match look.tails {
                Tails::Corner => 0,
                Tails::Drawn => 1,
            });
            times.set_active(look.time_always);
            let name = look.wallpaper.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
            wallpaper.set_subtitle(name.as_deref().unwrap_or(tr("None")));
            clear.set_visible(look.wallpaper.is_some());
            dim.scale.set_value(look.dim.into());
            dim.allow(dims(&look));
            pattern.set_selected(match look.pattern {
                Pattern::None => 0,
                Pattern::Dots => 1,
                Pattern::Doodles => 2,
            });
            let (can, why) = patterns(&look);
            pattern.set_sensitive(can);
            pattern.set_subtitle(why);
            theme.filling.set(false);
            for show in &show_colors {
                show();
            }
            show_themes();
            show_chat_list();
            show_motion();
            made.show(theme.manner());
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
        page.add(&last);
        root
    }

    /// Takes everything back, once the user is sure.
    fn restore_row(self: &Rc<Self>) -> adw::ActionRow {
        let row = adw::ActionRow::new();
        row.set_title(tr("Restore everything"));
        row.set_activatable(true);
        row.add_prefix(&gtk::Image::from_icon_name("edit-undo-symbolic"));
        let theme = Rc::downgrade(self);
        row.connect_activated(move |row| {
            let alert = adw::AlertDialog::new(Some(tr("Restore the look to its defaults?")), None);
            alert.add_responses(&[("cancel", tr("Cancel")), ("restore", tr("Restore everything"))]);
            alert.set_response_appearance("restore", adw::ResponseAppearance::Destructive);
            alert.set_default_response(Some("cancel"));
            alert.set_close_response("cancel");
            let theme = theme.clone();
            alert.connect_response(Some("restore"), move |_, _| {
                if let Some(theme) = theme.upgrade() {
                    theme.choose(|look| *look = look.restored());
                }
            });
            alert.present(Some(row));
            // The last answer would have the focus, and with it the Return key.
            if let Some(cancel) = alert.default_widget() {
                cancel.grab_focus();
            }
        });
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_waits_for_a_picture_is_greyed_and_says_so() {
        let plain = Appearance::default();
        assert_eq!(dims(&plain), (false, tr("Needs a background picture")));
        assert_eq!(patterns(&plain), (true, ""));
        let picture = Appearance { wallpaper: Some("/a.jpg".into()), ..plain };
        assert_eq!(dims(&picture), (true, ""));
        assert_eq!(patterns(&picture), (false, tr("Not used with a background picture")));
    }

    #[test]
    fn a_ready_made_theme_is_drawn_with_its_colours() {
        let look = Appearance::default().dressed("Ocean", false, (0x35, 0x84, 0xe4));
        let mut surface = cairo::ImageSurface::create(cairo::Format::Rgb24, MINI.0, MINI.1).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            draw_theme(&cr, &look, false, (0x35, 0x84, 0xe4), MINI.0.into(), MINI.1.into());
        }
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let at = |x: usize, y: usize| {
            let pixel = u32::from_ne_bytes(data[y * stride + x * 4..][..4].try_into().unwrap());
            format!("#{:06x}", pixel & 0xff_ffff)
        };
        // Behind both, the bubble of somebody at the left and that of the user.
        assert_eq!([at(36, 6), at(28, 26), at(44, 58)], ["#e8f0fa", "#ffffff", "#d0e3fa"]);
    }
}
