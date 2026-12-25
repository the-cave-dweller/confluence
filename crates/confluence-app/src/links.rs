//! The links in what somebody wrote: where they are, and opening one.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gio, glib, pango};
use gtk::prelude::*;

use crate::i18n::tr;
use crate::toasts::Toast;

const SCHEMES: [&str; 2] = ["https://", "http://"];
/// A link that is tapped again this soon was tapped twice in a row, which
/// opens it once.
const AGAIN: Duration = Duration::from_millis(700);
/// Movement after which a press on a link is no tap any more.
const STILL: f64 = 12.0;
/// What closes something that was opened before it.
const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// Whether a link ends before this character. The marks that turn the direction
/// of a text are none of its own: they could show another address than the one
/// that opens.
fn ends(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '<' | '>' | '"' | '`' | '«' | '»' | '“' | '”' | '„')
        || matches!(c, '，' | '。' | '、' | '；' | '：' | '！' | '？' | '（' | '）' | '「' | '」' | '『' | '』' | '【' | '】' | '《' | '》')
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// Takes off what belongs to the sentence around a link: the full stop after it,
/// and a bracket that was opened before it.
fn bare(link: &str) -> &str {
    let mut link = link;
    while let Some(last) = link.chars().last() {
        let of_the_sentence = match PAIRS.iter().find(|(_, close)| *close == last) {
            Some((open, close)) => link.matches(*close).count() > link.matches(*open).count(),
            None => matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '’' | '…'),
        };
        if !of_the_sentence {
            break;
        }
        link = &link[..link.len() - last.len_utf8()];
    }
    link
}

/// The link that begins where `text` does, if one does.
fn at_start(text: &str) -> Option<&str> {
    let scheme = SCHEMES.iter().find(|scheme| text.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)))?;
    let link = bare(&text[..text.find(ends).unwrap_or(text.len())]);
    let address = link.get(scheme.len()..)?;
    address.starts_with(|c: char| c.is_alphanumeric() || c == '[').then_some(link)
}

/// Where the links of a text are, in their order: `http` and `https`, without
/// what the sentence puts after them.
pub fn find(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut before = None;
    for (at, c) in text.char_indices() {
        // Not in the middle of a word, nor of the link before.
        let begins = !before.replace(c).is_some_and(|before: char| before.is_ascii_alphanumeric());
        if begins
            && found.last().is_none_or(|last| at >= last.end)
            && let Some(link) = at_start(&text[at..])
        {
            found.push(at..at + link.len());
        }
    }
    found
}

/// A text as markup, with its links to be tapped. Everything else shows as it
/// was written. `None` when there is no link.
pub fn markup(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut from = 0;
    for at in find(text) {
        let link = glib::markup_escape_text(&text[at.clone()]);
        out += &glib::markup_escape_text(&text[from..at.start]);
        out += &format!("<a href=\"{link}\">{link}</a>");
        from = at.end;
    }
    (from > 0).then(|| out + &glib::markup_escape_text(&text[from..]))
}

/// The link of a label at one of its points.
pub fn at(label: &gtk::Label, x: f64, y: f64) -> Option<String> {
    let layout = label.layout();
    let (left, top) = label.layout_offsets();
    let (x, y) = (x - f64::from(left), y - f64::from(top));
    let (inside, index, _) = layout.xy_to_index((x * f64::from(pango::SCALE)) as i32, (y * f64::from(pango::SCALE)) as i32);
    let text = label.text();
    let link = find(&text).into_iter().find(|link| inside && link.contains(&(index as usize)))?;
    Some(text[link].to_string())
}

/// What a widget of the toolkit hears its own clicks with.
fn clicks_of(widget: &impl IsA<gtk::Widget>) -> Option<gtk::GestureClick> {
    widget.observe_controllers().into_iter().flatten().find_map(|own| own.downcast::<gtk::GestureClick>().ok())
}

/// Has a press that goes somewhere else be no click, wherever it ends: a
/// message is pulled and scrolled from its links as well.
fn only_still(widget: &impl IsA<gtk::Widget>, clicks: &gtk::GestureClick) {
    let moves = gtk::GestureDrag::new();
    moves.set_propagation_phase(gtk::PropagationPhase::Capture);
    let of = clicks.downgrade();
    moves.connect_drag_update(move |_, dx, dy| {
        if let Some(clicks) = of.upgrade().filter(|_| dx.hypot(dy) >= STILL) {
            clicks.reset();
        }
    });
    widget.add_controller(moves.clone());
    // A button takes the press for itself, and for those in its group.
    moves.group_with(clicks);
}

/// The same for a button that opens a link.
pub fn only_taps(button: &gtk::Button) {
    if let Some(clicks) = clicks_of(button) {
        only_still(button, &clicks);
    }
}

/// Shows the links of `markup` in a label, and tells of one that is tapped, or
/// chosen with the keyboard.
pub fn show(label: &gtk::Label, markup: &str, chosen: impl Fn(&str) + 'static) {
    label.set_markup(markup);
    // A hyphen where an address goes on in another line would look like one of
    // its own.
    let whole = pango::AttrList::new();
    whole.insert(pango::AttrInt::new_insert_hyphens(false));
    label.set_attributes(Some(&whole));
    // A label takes the press on a link for itself at once, and nothing would
    // be left for holding the message under it or for pulling that. Letting go
    // on the link is what counts here, when nobody else took the finger.
    let chosen = Rc::new(chosen);
    if let Some(own) = clicks_of(label) {
        own.set_propagation_phase(gtk::PropagationPhase::None);
        let tap = gtk::GestureClick::new();
        let pressed: Rc<RefCell<Option<String>>> = Rc::default();
        let held = pressed.clone();
        let link_at = |tap: &gtk::GestureClick, x, y| tap.widget().and_downcast::<gtk::Label>().and_then(|label| at(&label, x, y));
        tap.connect_pressed(move |tap, _, x, y| {
            held.replace(link_at(tap, x, y));
        });
        let chosen = chosen.clone();
        tap.connect_released(move |tap, _, x, y| {
            if let Some(link) = pressed.take().filter(|link| link_at(tap, x, y).as_ref() == Some(link)) {
                chosen(&link);
            }
        });
        label.add_controller(tap.clone());
        only_still(label, &tap);
    }
    label.connect_activate_link(move |_, link| {
        chosen(link);
        glib::Propagation::Stop
    });
}

/// The link that was opened last, and when.
#[derive(Default)]
struct Last(Option<(String, Instant)>);

impl Last {
    /// Whether a link that is tapped now is to be opened.
    fn opens(&mut self, link: &str, now: Instant) -> bool {
        let again = self.0.as_ref().is_some_and(|(last, at)| last == link && now.duration_since(*at) < AGAIN);
        if !again {
            self.0 = Some((link.to_string(), now));
        }
        !again
    }
}

/// Opens a link with the program the user has for them.
pub fn open(link: &str, over: &impl IsA<gtk::Widget>, toast: &Toast) {
    thread_local!(static LAST: RefCell<Last> = RefCell::default());
    if !LAST.with_borrow_mut(|last| last.opens(link, Instant::now())) {
        return;
    }
    let window = over.root().and_downcast::<gtk::Window>();
    let toast = toast.clone();
    gtk::UriLauncher::new(link).launch(window.as_ref(), gio::Cancellable::NONE, move |result| {
        let Err(e) = result else { return };
        // The user changed their mind in the list of programs.
        if !e.matches(gtk::DialogError::Dismissed) {
            log::warn!("[ui] opening a link: {e}");
            toast(tr("Could not open the link").to_string());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(text: &str) -> Vec<&str> {
        find(text).into_iter().map(|at| &text[at]).collect()
    }

    #[test]
    fn a_link_that_is_tapped_twice_opens_once() {
        let (mut last, start) = (Last::default(), Instant::now());
        assert!(last.opens("https://a.example", start));
        assert!(!last.opens("https://a.example", start + AGAIN / 4) && !last.opens("https://a.example", start + AGAIN / 2));
        // Another one opens, and the same one when the user wants it again.
        assert!(last.opens("https://b.example", start + AGAIN / 2));
        assert!(!last.opens("https://b.example", start + AGAIN));
        assert!(last.opens("https://b.example", start + AGAIN / 2 + AGAIN));
    }

    #[test]
    fn only_a_link_becomes_markup() {
        assert_eq!(markup("No <b>link</b> & nothing"), None);
        assert_eq!(markup("").as_deref(), None);
        assert_eq!(markup("https://a.example").as_deref(), Some("<a href=\"https://a.example\">https://a.example</a>"));
        // What somebody wrote stays as it was written.
        assert_eq!(
            markup("<b>Look</b>: https://a.example/?a=1&b='2' & <a href=\"http://b.example\">here</a>").as_deref(),
            Some(concat!(
                "&lt;b&gt;Look&lt;/b&gt;: ",
                "<a href=\"https://a.example/?a=1&amp;b=&apos;2\">https://a.example/?a=1&amp;b=&apos;2</a>&apos; &amp; ",
                "&lt;a href=&quot;<a href=\"http://b.example\">http://b.example</a>&quot;&gt;here&lt;/a&gt;"
            ))
        );
        // Nothing that is no page can be reached.
        for text in ["javascript:alert(1)", "file:///etc/passwd", "tel:112"] {
            assert_eq!(markup(text), None, "{text}");
        }
    }

    #[test]
    fn a_link_goes_up_to_the_end_of_its_address() {
        assert_eq!(links("https://example.org"), ["https://example.org"]);
        assert_eq!(links("See http://example.org/a?b=c&d=%20#e and tell me"), ["http://example.org/a?b=c&d=%20#e"]);
        assert_eq!(links("one\nhttps://a.example\nhttps://b.example/\t"), ["https://a.example", "https://b.example/"]);
        assert_eq!(links("HTTPS://Example.org/A"), ["HTTPS://Example.org/A"]);
        assert_eq!(links("http://localhost:8080/x http://[::1]/ https://münchen.example/straße"), [
            "http://localhost:8080/x",
            "http://[::1]/",
            "https://münchen.example/straße",
        ]);
        // One in an address is a part of it.
        assert_eq!(links("https://a.example/?to=https://b.example/"), ["https://a.example/?to=https://b.example/"]);
    }

    #[test]
    fn what_the_sentence_puts_after_it_is_left_out() {
        for after in [".", ",", ";", ":", "!", "?", "...", "…", ")", "]", "}", ").", "?)", "'", "\"", ">", "»", "”", "’", "。", "）"] {
            assert_eq!(links(&format!("https://example.org/a{after}")), ["https://example.org/a"], "{after}");
            assert_eq!(links(&format!("https://example.org/a{after} And more")), ["https://example.org/a"], "{after}");
        }
        assert_eq!(links("(see https://example.org/a)"), ["https://example.org/a"]);
        assert_eq!(links("<https://example.org/a>, \"http://b.example\"."), ["https://example.org/a", "http://b.example"]);
        // A bracket of its own stays.
        assert_eq!(links("https://example.org/Comet_(1997)"), ["https://example.org/Comet_(1997)"]);
        assert_eq!(links("(https://example.org/Comet_(1997))."), ["https://example.org/Comet_(1997)"]);
        assert_eq!(links("https://example.org/a.b,c;d!e"), ["https://example.org/a.b,c;d!e"]);
    }

    #[test]
    fn a_text_about_links_has_none() {
        for text in ["", "http", "The https of the site", "http://", "https://.", "https:// example.org", "http:/example.org", "http:example.org",
            "ftp://example.org", "www.example.org", "javascript:alert(1)", "xhttp://example.org", "http://)", "https://..."]
        {
            assert_eq!(links(text), [""; 0], "{text}");
        }
    }

    #[test]
    fn no_letter_is_cut_in_two() {
        assert_eq!(links("¡Mira!https://example.org/ñ…"), ["https://example.org/ñ"]);
        assert_eq!(links("🔭https://example.org/🔭 🔭"), ["https://example.org/🔭"]);
        assert_eq!(links("é http"), [""; 0]);
        // A mark that turns the direction of the text ends it.
        assert_eq!(links("https://example.org/\u{202e}gpj.exe"), ["https://example.org/"]);
    }
}
