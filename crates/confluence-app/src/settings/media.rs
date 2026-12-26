//! What is downloaded by itself, how voice messages play, and the stickers of
//! the networks.

use adw::prelude::*;
use confluence_core::model::{DownloadRule, Settings};
use serde_json::{Value, json};

use super::pages::empty;
use super::rows::{Net, Page, Part, Row};
use super::{Choices, Dialog};
use crate::i18n::{tr, trf, trf2};
use crate::sticker_sync::SyncRow;

/// The sizes a rule may have, in MB. None is without a limit.
const LARGEST: [u32; 8] = [1, 2, 5, 10, 25, 50, 100, 0];

/// A size in the unit it is set in.
fn megabytes(size: u32) -> String {
    if size == 0 { tr("No limit").to_string() } else { format!("{size} MB") }
}

/// The sizes to choose from, with the one that is set when it is another.
fn largest_choices(now: &Value) -> Choices {
    let now = now.as_u64().and_then(|size| u32::try_from(size).ok()).unwrap_or_default();
    let mut sizes = LARGEST.to_vec();
    if !sizes.contains(&now) {
        let at = sizes.iter().position(|size| *size > now).unwrap_or(sizes.len() - 1);
        sizes.insert(at, now);
    }
    sizes.into_iter().map(|size| (json!(size), megabytes(size))).collect()
}

/// The kinds of files a rule lets through, as in "Pictures, voice messages".
fn kinds(rule: &DownloadRule) -> String {
    let all = [
        (rule.images, tr("Pictures")),
        (rule.voice, tr("Voice messages")),
        (rule.audio, tr("Audio")),
        (rule.video, tr("Videos")),
        (rule.files, tr("Files")),
    ];
    let mut on = all.into_iter().filter(|(on, _)| *on).map(|(_, name)| name);
    // The others are in the middle of the sentence.
    let first = on.next().unwrap_or(tr("Nothing")).to_string();
    on.fold(first, |said, name| format!("{said}, {}", name.to_lowercase()))
}

/// A rule in one line.
fn rule_summary(rule: &DownloadRule) -> String {
    let kinds = kinds(rule);
    let none = !(rule.images || rule.voice || rule.audio || rule.video || rule.files);
    if none || rule.max_mb == 0 { kinds } else { format!("{kinds} · {}", trf("up to {}", &megabytes(rule.max_mb))) }
}

/// Both rules, for the index.
pub fn summary(settings: &Settings) -> String {
    let [wifi, mobile] = [&settings.auto_download.unmetered, &settings.auto_download.metered].map(|rule| kinds(rule).to_lowercase());
    trf2("Wi-Fi: {} · mobile data: {}", &wifi, &mobile)
}

fn rule_of(settings: &Settings, net: Net) -> &DownloadRule {
    match net {
        Net::Unmetered => &settings.auto_download.unmetered,
        Net::Metered => &settings.auto_download.metered,
    }
}

impl Dialog {
    pub(super) fn media(&self) -> adw::PreferencesPage {
        let page = empty(Page::Media);
        page.add(&self.downloads());
        page.add(&self.voice());
        page.add(&self.stickers());
        page
    }

    fn downloads(&self) -> adw::PreferencesGroup {
        let group = self.group(tr("Automatic download"), &[Row::Downloads(Net::Unmetered)]);
        for (net, title) in [(Net::Unmetered, tr("On Wi-Fi or cable")), (Net::Metered, tr("On mobile data"))] {
            let expander = adw::ExpanderRow::new();
            expander.set_title(title);
            for part in Part::ALL {
                let row = Row::Rule(net, part);
                let name = match part {
                    Part::Images => tr("Pictures"),
                    Part::Voice => tr("Voice messages"),
                    Part::Audio => tr("Audio files"),
                    Part::Video => tr("Videos"),
                    Part::Files => tr("Files"),
                    Part::Direct => tr("Private chats"),
                    Part::Groups => tr("Groups"),
                    Part::Channels => tr("Channels"),
                    Part::Largest => {
                        expander.add_row(&self.choice(row, tr("Largest file"), largest_choices));
                        continue;
                    }
                };
                expander.add_row(&self.switch(row, name, ""));
            }
            group.add(&expander);
            self.bind(move |view| expander.set_subtitle(&rule_summary(rule_of(&view.settings, net))));
        }
        let always = gtk::Label::new(Some(tr("Stickers always download.")));
        always.set_xalign(0.0);
        always.set_wrap(true);
        always.add_css_class("caption");
        always.add_css_class("dim-label");
        always.add_css_class("settings-footer");
        group.add(&always);
        let shown = group.clone();
        self.bind(move |view| {
            let now = if view.status.metered { tr("Connection now: mobile data (metered)") } else { tr("Connection now: Wi-Fi or cable") };
            shown.set_description(Some(now));
        });
        group
    }

    fn voice(&self) -> adw::PreferencesGroup {
        let group = self.group(tr("Voice messages"), &[Row::ContinueNext]);
        group.add(&self.switch(Row::ContinueNext, tr("Play the next one automatically"), ""));
        let converter = adw::ActionRow::new();
        converter.set_title(tr("Converter for voice messages"));
        let warning = gtk::Image::from_icon_name("dialog-warning-symbolic");
        warning.add_css_class("warning");
        group.add(&converter);
        self.bind(move |view| {
            let program = view.status.voice_converter.as_deref();
            converter.set_subtitle(match program {
                Some("ffmpeg") => "ffmpeg",
                Some("gstreamer") => "GStreamer",
                Some(other) => other,
                None => tr(
                    "Not installed. Audio files that are not Ogg/Opus cannot be sent as voice messages. Install ffmpeg or gstreamer1.0-tools.",
                ),
            });
            // Its place would be kept if it were only hidden.
            match (program, warning.parent()) {
                (None, None) => {
                    converter.add_prefix(&warning);
                    converter.add_css_class("missing");
                }
                (Some(_), Some(_)) => {
                    converter.remove(&warning);
                    converter.remove_css_class("missing");
                }
                _ => {}
            }
        });
        group
    }

    fn stickers(&self) -> adw::PreferencesGroup {
        let group = self.group(tr("Stickers"), &[Row::ImportStickers, Row::SyncStickers]);
        let which = tr("Favourites, recent ones and packs of your accounts");
        group.add(&self.switch(Row::ImportStickers, tr("Bring in my stickers from each network"), which));
        let sync = SyncRow::new(self.client.clone(), &self.accounts.borrow(), self.toast.clone());
        group.add(&sync.row);
        group.add(&sync.progress);
        let undo = gtk::Button::with_label(tr("Remove the copies"));
        undo.set_halign(gtk::Align::Start);
        undo.add_css_class("settings-button");
        sync.undo.bind_property("enabled", &undo, "visible").sync_create().build();
        let action = sync.undo.downgrade();
        undo.connect_clicked(move |_| {
            if let Some(action) = action.upgrade() {
                action.activate(None);
            }
        });
        group.add(&undo);
        *self.sync.borrow_mut() = Some(sync);
        group
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_choices_round_trip() {
        let names = |now: u32| -> Vec<String> { largest_choices(&json!(now)).into_iter().map(|(_, name)| name).collect() };
        let last = tr("No limit");
        assert_eq!(names(25), ["1 MB", "2 MB", "5 MB", "10 MB", "25 MB", "50 MB", "100 MB", last]);
        assert_eq!(megabytes(0), last);
        // Each says what it sets, and what is set is always there.
        for size in LARGEST.into_iter().chain([3, 40, 4000]) {
            let choices = largest_choices(&json!(size));
            let (_, name) = choices.iter().find(|(value, _)| *value == json!(size)).unwrap();
            assert_eq!(*name, megabytes(size));
        }
        // Another one is in its place, and kept.
        assert_eq!(names(40)[4..7], ["25 MB", "40 MB", "50 MB"]);
        assert_eq!(names(4000)[6..], ["100 MB", "4000 MB", last]);
    }

    #[test]
    fn rule_summary_lists_what_is_on() {
        let nothing = DownloadRule { images: false, voice: false, audio: false, video: false, files: false, ..DownloadRule::unmetered() };
        assert_eq!(rule_summary(&nothing), tr("Nothing"));
        let some = DownloadRule { images: true, voice: true, max_mb: 2, ..nothing };
        let both = format!("{}, {}", tr("Pictures"), tr("Voice messages").to_lowercase());
        assert_eq!(rule_summary(&some), format!("{both} · {}", trf("up to {}", "2 MB")));
        assert_eq!(rule_summary(&DownloadRule { max_mb: 0, ..some }), both);
        // A single one begins the sentence, whichever it is.
        assert_eq!(rule_summary(&DownloadRule { files: true, max_mb: 0, ..nothing }), tr("Files"));
    }

    #[test]
    fn the_index_tells_both_connections() {
        let mut settings = Settings::default();
        settings.auto_download.metered = DownloadRule { images: false, voice: false, ..DownloadRule::metered() };
        let said = summary(&settings);
        assert!(said.starts_with("Wi-Fi: ") && said.contains(&tr("Voice messages").to_lowercase()), "{said}");
        assert!(said.ends_with(&tr("Nothing").to_lowercase()), "{said}");
    }
}
