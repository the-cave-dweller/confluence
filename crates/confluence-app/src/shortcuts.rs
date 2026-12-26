//! The keys there are, in a window of their own.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::tr;

/// What the keys do, by what they are for: the keys as the toolkit writes them,
/// and the words. The tabs have a number each, up to nine.
const KEYS: [(&str, &[(&str, &str)]); 3] = [
    (
        "General",
        &[
            ("<Control>comma", "Settings"),
            ("<Control>question", "Keyboard shortcuts"),
            ("Escape", "Close the page or the panel"),
        ],
    ),
    (
        "Chats",
        &[
            ("<Control>k <Control>f", "Search chats"),
            ("<Control>n", "New conversation"),
            ("<Alt>Up", "Previous chat"),
            ("<Alt>Down", "Next chat"),
            ("<Control>1...9 <Control>Tab", "Switch tab"),
        ],
    ),
    ("Messages", &[("Up", "Edit the last message")]),
];

/// The description the toolkit builds it from: there is no other way to fill
/// one with the version that is needed at least.
fn description() -> String {
    let title = |text: &'static str| format!(r#"<property name="title">{}</property>"#, glib::markup_escape_text(tr(text)));
    let mut groups = String::new();
    for (group, keys) in KEYS {
        groups += &format!(r#"<child><object class="GtkShortcutsGroup">{}"#, title(group));
        for (keys, what) in keys {
            groups += &format!(
                r#"<child><object class="GtkShortcutsShortcut"><property name="accelerator">{}</property>{}</object></child>"#,
                glib::markup_escape_text(keys),
                title(what),
            );
        }
        groups += "</object></child>";
    }
    format!(
        r#"<interface><object class="GtkShortcutsWindow" id="keys"><property name="modal">1</property><child><object class="GtkShortcutsSection"><property name="section-name">keys</property><property name="max-height">12</property>{groups}</object></child></object></interface>"#
    )
}

/// Shows the keys over a window.
pub fn show(over: &impl IsA<gtk::Window>) {
    let builder = gtk::Builder::from_string(&description());
    let Some(window) = builder.object::<gtk::ShortcutsWindow>("keys") else {
        return log::error!("[ui] the window with the keys cannot be built");
    };
    window.set_transient_for(Some(over));
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_description_holds_every_key() {
        let all = description();
        let keys: usize = KEYS.iter().map(|(_, keys)| keys.len()).sum();
        assert_eq!(all.matches("<object class=\"GtkShortcutsShortcut\">").count(), keys);
        assert!(all.contains("&lt;Control&gt;k &lt;Control&gt;f"), "{all}");
        assert!(all.contains(&*glib::markup_escape_text(tr("Edit the last message"))));
        // What is opened is closed.
        for tag in ["object", "child", "property", "interface"] {
            let (open, close) = (all.matches(&format!("<{tag}")).count(), all.matches(&format!("</{tag}>")).count());
            assert_eq!(open, close, "{tag}");
        }
    }
}
