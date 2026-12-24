//! Text as it is compared: without upper case and without accents.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// The letters of a text alone, so that `cancion` finds `Canción`.
pub fn fold(text: &str) -> String {
    text.to_lowercase().nfd().filter(|c| !is_combining_mark(*c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_strips_accents_and_case() {
        for (text, folded) in [
            ("Canción", "cancion"),
            ("ÍÑIGO Sáenz", "inigo saenz"),
            // Written with a mark of its own after the letter.
            ("Cafe\u{301}", "cafe"),
            ("Élena", "elena"),
            ("Ёлка", "елка"),
            ("100% 🙂_", "100% 🙂_"),
            ("", ""),
        ] {
            assert_eq!(fold(text), folded, "{text}");
        }
    }
}
