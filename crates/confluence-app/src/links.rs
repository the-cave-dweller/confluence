//! The links in what somebody wrote: where they are, and opening one.

use std::ops::Range;

use gtk::gio;
use gtk::prelude::*;

use crate::i18n::tr;
use crate::toasts::Toast;

const SCHEMES: [&str; 2] = ["https://", "http://"];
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

/// Opens a link with the program the user has for them.
pub fn open(link: &str, over: &impl IsA<gtk::Widget>, toast: &Toast) {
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
