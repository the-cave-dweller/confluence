//! Formatted text: as Matrix writes it, and what is left of the formatting
//! when a text changes.

use confluence_core::model::TextEntity;

/// What an address in a text may start with.
const ADDRESSES: &[&str] = &["https://", "http://", "ftp://", "mailto:", "magnet:"];
/// Kinds that say how the words look and not what they are.
const LOOKS: &[&str] = &["bold", "italic", "underline", "strike", "code", "pre", "quote", "spoiler"];

/// The formatted form of a text, or nothing when it is a plain one.
pub fn to_html(body: &str, entities: &[TextEntity]) -> Option<String> {
    let letters: Vec<char> = body.chars().collect();
    let mut stretches: Vec<(usize, usize, String, &'static str)> = entities
        .iter()
        .filter_map(|entity| {
            let (start, end) = range(entity, letters.len());
            let (open, close) = tags(entity)?;
            (start < end).then_some((start, end, open, close))
        })
        .collect();
    if stretches.is_empty() {
        return None;
    }
    // Of two that start together, the longer one goes around the other.
    stretches.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));

    let mut html = String::new();
    let mut open: Vec<usize> = Vec::new();
    let mut next = 0;
    for place in 0..=letters.len() {
        // The tags inside one that ends are closed with it and opened again.
        if let Some(first) = open.iter().position(|&at| stretches[at].1 == place) {
            let inner = open.split_off(first);
            inner.iter().rev().for_each(|&at| html.push_str(stretches[at].3));
            for at in inner.into_iter().filter(|&at| stretches[at].1 > place) {
                html.push_str(&stretches[at].2);
                open.push(at);
            }
        }
        while stretches.get(next).is_some_and(|stretch| stretch.0 == place) {
            html.push_str(&stretches[next].2);
            open.push(next);
            next += 1;
        }
        match letters.get(place) {
            Some('\n') if !open.iter().any(|&at| stretches[at].3.starts_with("</code>")) => html.push_str("<br>"),
            Some(letter) => push_escaped(&mut html, *letter),
            None => {}
        }
    }
    Some(html)
}

fn range(entity: &TextEntity, length: usize) -> (usize, usize) {
    let start = (entity.start as usize).min(length);
    (start, (start + entity.len as usize).min(length))
}

fn tags(entity: &TextEntity) -> Option<(String, &'static str)> {
    let plain = |open: &str, close| Some((open.to_string(), close));
    let value = entity.value.as_deref().unwrap_or_default();
    match entity.kind.as_str() {
        "bold" => plain("<strong>", "</strong>"),
        "italic" => plain("<em>", "</em>"),
        "underline" => plain("<u>", "</u>"),
        "strike" => plain("<del>", "</del>"),
        "code" => plain("<code>", "</code>"),
        "pre" if value.is_empty() => plain("<pre><code>", "</code></pre>"),
        "pre" => Some((format!("<pre><code class=\"language-{}\">", escaped(value)), "</code></pre>")),
        "quote" => plain("<blockquote>", "</blockquote>"),
        "spoiler" => plain("<span data-mx-spoiler>", "</span>"),
        "link" if ADDRESSES.iter().any(|start| value.starts_with(start)) => {
            Some((format!("<a href=\"{}\">", escaped(value)), "</a>"))
        }
        "mention" if value.starts_with('@') => {
            Some((format!("<a href=\"https://matrix.to/#/{}\">", escaped(value)), "</a>"))
        }
        _ => None,
    }
}

fn escaped(text: &str) -> String {
    let mut html = String::new();
    text.chars().for_each(|letter| push_escaped(&mut html, letter));
    html
}

fn push_escaped(html: &mut String, letter: char) {
    match letter {
        '&' => html.push_str("&amp;"),
        '<' => html.push_str("&lt;"),
        '>' => html.push_str("&gt;"),
        '"' => html.push_str("&quot;"),
        letter => html.push(letter),
    }
}

/// The formatting of a text on the one that takes its place: it stays on the
/// words that are still there. Correcting a letter leaves a word bold.
pub fn carried(old: &str, entities: &[TextEntity], new: &str) -> Vec<TextEntity> {
    if old == new || entities.is_empty() {
        return entities.to_vec();
    }
    let (old, new): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let same = |pairs: &mut dyn Iterator<Item = (&char, &char)>| pairs.take_while(|(a, b)| a == b).count();
    let before = same(&mut old.iter().zip(&new));
    let after = same(&mut old[before..].iter().rev().zip(new[before..].iter().rev()));
    // Where the changed part ends in the one and in the other.
    let (old_end, new_end) = (old.len() - after, new.len() - after);

    let place = |entity: &TextEntity| -> Option<(usize, usize)> {
        let (start, end) = range(entity, old.len());
        if start >= end {
            return None;
        }
        if end <= before {
            return Some((start, end));
        }
        if start >= old_end {
            return Some((start - old_end + new_end, end - old_end + new_end));
        }
        let words = &old[start..end];
        if let (Some(_), Some(at)) = (only(&old, words), only(&new, words)) {
            return Some((at, at + words.len()));
        }
        let around = LOOKS.contains(&entity.kind.as_str()) && start <= before && end >= old_end;
        let kept = before.saturating_sub(start) + end.saturating_sub(old_end);
        (around && 2 * kept >= words.len()).then(|| (start, end - old_end + new_end))
    };
    let moved = |entity: &TextEntity| {
        let (start, end) = place(entity)?;
        Some(TextEntity { start: start as u32, len: (end - start) as u32, ..entity.clone() })
    };
    entities.iter().filter_map(moved).collect()
}

/// Where some letters stand in a text, when they stand there once.
fn only(text: &[char], letters: &[char]) -> Option<usize> {
    let mut places = text.windows(letters.len()).enumerate().filter(|(_, part)| *part == letters);
    let place = places.next()?.0;
    places.next().is_none().then_some(place)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(kind: &str, start: u32, len: u32) -> TextEntity {
        TextEntity { kind: kind.into(), start, len, ..Default::default() }
    }

    fn with(value: &str, entity: TextEntity) -> TextEntity {
        TextEntity { value: Some(value.into()), ..entity }
    }

    #[test]
    fn formatted_text_is_written_as_html() {
        assert_eq!(to_html("a < b", &[]), None);
        assert_eq!(to_html("#tag", &[entity("hashtag", 0, 4)]), None);
        let html = to_html("ñandú & <co>\nfin", &[entity("bold", 0, 5), entity("italic", 6, 1)]);
        assert_eq!(html.as_deref(), Some("<strong>ñandú</strong> <em>&amp;</em> &lt;co&gt;<br>fin"));
        // Across each other, each tag still ends inside the one it is in.
        let html = to_html("abcdef", &[entity("bold", 0, 4), entity("italic", 2, 4)]);
        assert_eq!(html.as_deref(), Some("<strong>ab<em>cd</em></strong><em>ef</em>"));
        // Past the end of the text there is nothing to format.
        assert_eq!(to_html("ab", &[entity("bold", 1, 90)]).as_deref(), Some("a<strong>b</strong>"));
        assert_eq!(to_html("ab", &[entity("bold", u32::MAX, u32::MAX)]), None);
        let html = to_html("a\nb", &[with("rust", entity("pre", 0, 3))]);
        assert_eq!(html.as_deref(), Some("<pre><code class=\"language-rust\">a\nb</code></pre>"));
    }

    #[test]
    fn only_addresses_become_links() {
        let link = |value: &str| to_html("here", &[with(value, entity("link", 0, 4))]);
        assert_eq!(link("https://x.org/?a=\"").as_deref(), Some("<a href=\"https://x.org/?a=&quot;\">here</a>"));
        assert_eq!(link("javascript:alert(1)"), None);
        let ana = to_html("Ana", &[with("@ana:x", entity("mention", 0, 3))]);
        assert_eq!(ana.as_deref(), Some("<a href=\"https://matrix.to/#/@ana:x\">Ana</a>"));
    }

    #[test]
    fn formatting_stays_on_its_words() {
        let bold = |start, len| vec![entity("bold", start, len)];
        // Before, inside and after the formatted word.
        assert_eq!(carried("so helo there", &bold(3, 4), "so hello there"), bold(3, 5));
        assert_eq!(carried("so hello ther", &bold(3, 5), "so hello there"), bold(3, 5));
        assert_eq!(carried("s hello there", &bold(2, 5), "so hello there"), bold(3, 5));
        // Moved with its word, and gone with it.
        assert_eq!(carried("one two three", &bold(0, 3), "two three one"), bold(10, 3));
        assert_eq!(carried("one two", &bold(0, 3), "ten two"), []);
        assert_eq!(carried("one", &bold(0, 3), ""), []);
        // Another word is not the person that was named.
        let ana = with("@ana:x", entity("mention", 0, 4));
        assert_eq!(carried("@Ana hello", std::slice::from_ref(&ana), "@Ane hello"), []);
        assert_eq!(carried("@Ana hello", std::slice::from_ref(&ana), "@Ana bye"), [ana]);
    }
}
