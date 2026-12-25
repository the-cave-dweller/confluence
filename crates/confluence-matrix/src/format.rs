//! Formatted text: as Matrix reads and writes it, and what is left of the
//! formatting when a text changes.

use std::collections::HashMap;

use confluence_core::model::TextEntity;
use matrix_sdk::ruma::matrix_uri::MatrixId;
use matrix_sdk::ruma::{MatrixToUri, MatrixUri, OwnedMxcUri, UserId};
use ruma_html::{
    ElementAttributesSchemes, ElementData, Html, ListBehavior, NodeData, NodeRef, PropertiesNames, SanitizerConfig,
};

use crate::timeline::{ADDRESS, CUSTOM};

/// What an address in a text may start with.
const ADDRESSES: &[&str] = &["https://", "http://", "ftp://", "mailto:", "magnet:"];
/// Kinds that say how the words look and not what they are.
const LOOKS: &[&str] = &["bold", "italic", "underline", "strike", "code", "pre", "quote", "spoiler"];
/// What is read of a formatted text: longer ones, and those with more tags,
/// are shown as the plain text that comes with them.
const LONGEST: usize = 64 << 10;
const MOST_TAGS: usize = 8000;
/// Tags inside each other that are followed.
const DEEPEST: u32 = 50;
/// What stands in a text for a picture without a name.
const NAMELESS: &str = "\u{fffd}";

/// The words of a formatted text, and their formatting. `name` tells how a
/// person is called now, to show that instead of what the sender wrote.
/// Nothing for one that would take too long to read.
pub fn from_html(html: &str, name: &dyn Fn(&str) -> Option<String>) -> Option<(String, Vec<TextEntity>)> {
    if html.len() > LONGEST || html.bytes().filter(|byte| *byte == b'<').count() > MOST_TAGS {
        return None;
    }
    let html = Html::parse(html);
    // The library lets go of the tags one inside the other. Thousands of them
    // would not fit on the stack, unless each is still held from here.
    let mut held: Vec<NodeRef> = Vec::new();
    let mut waiting: Vec<NodeRef> = html.children().collect();
    while let Some(node) = waiting.pop() {
        waiting.extend(node.children());
        held.push(node);
    }
    // The description of a picture is kept wherever the picture is.
    let anywhere = [PropertiesNames { parent: "src", properties: &["https", "http", "data", "cid"] }];
    let pictures = ElementAttributesSchemes { element: "img", attr_schemes: &anywhere };
    let config = SanitizerConfig::compat().remove_reply_fallback().max_depth(DEEPEST);
    let config = config.remove_elements(["script", "style"]).allow_schemes([pictures], ListBehavior::Add);
    html.sanitize_with(&config);

    let mut reader = Reader {
        text: String::new(),
        length: 0,
        entities: Vec::new(),
        lines: 0,
        space: false,
        marked: None,
        verbatim: false,
        lists: Vec::new(),
        cell: false,
        name,
    };
    html.children().for_each(|node| reader.node(&node));
    drop(html);
    drop(held);
    Some((reader.text, joined(reader.entities)))
}

/// Reads the tags in their order.
struct Reader<'a> {
    text: String,
    /// Letters of the text.
    length: u32,
    entities: Vec<TextEntity>,
    /// What goes in before the next letter: ends of lines, else a space.
    lines: usize,
    space: bool,
    /// Length of the text after the mark of an item of a list, which goes on
    /// in the same line.
    marked: Option<u32>,
    /// White space is kept as it comes.
    verbatim: bool,
    /// The lists around, each with the number of its next item if it has them.
    lists: Vec<Option<u32>>,
    /// A cell came before in this line of a table.
    cell: bool,
    name: &'a dyn Fn(&str) -> Option<String>,
}

fn attribute(element: &ElementData, name: &str) -> Option<String> {
    let attributes = element.attrs.borrow();
    attributes.iter().find(|attribute| &*attribute.name.local == name).map(|attribute| attribute.value.to_string())
}

/// The person that an address leads to.
fn person(address: &str) -> Option<String> {
    let id = match MatrixToUri::parse(address) {
        Ok(uri) => uri.id().clone(),
        Err(_) => MatrixUri::parse(address).ok()?.id().clone(),
    };
    match id {
        MatrixId::User(user) => Some(user.to_string()),
        _ => None,
    }
}

impl Reader<'_> {
    fn write(&mut self, text: &str) {
        for letter in text.chars() {
            if !self.verbatim && matches!(letter, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                self.space = true;
            } else {
                self.go_on();
                self.put(letter);
            }
        }
    }

    fn put(&mut self, letter: char) {
        self.text.push(letter);
        self.length += 1;
    }

    /// Puts in what was left for when something follows.
    fn go_on(&mut self) {
        let (lines, space) = (std::mem::take(&mut self.lines), std::mem::take(&mut self.space));
        if self.text.is_empty() {
            return;
        }
        if lines > 0 {
            (0..lines).for_each(|_| self.put('\n'));
        } else if space && !self.text.ends_with([' ', '\n']) {
            self.put(' ');
        }
    }

    /// What follows starts a line, with others left empty before it.
    fn block(&mut self, lines: usize) {
        if self.marked != Some(self.length) {
            self.lines = self.lines.max(lines);
        }
    }

    fn inside(&mut self, node: &NodeRef) {
        node.children().for_each(|child| self.node(&child));
    }

    fn node(&mut self, node: &NodeRef) {
        match node.data() {
            NodeData::Text(text) => self.write(&text.borrow()),
            NodeData::Element(element) => self.element(node, element),
            _ => {}
        }
    }

    /// Reads what is inside a tag as something of a kind.
    fn marked_as(&mut self, kind: &str, value: Option<String>, node: &NodeRef) {
        let from = (self.length, self.text.len());
        self.inside(node);
        self.mark(TextEntity { kind: kind.into(), value, ..Default::default() }, from);
    }

    /// Puts the formatting on what was written since `from`, given in letters
    /// and in bytes.
    fn mark(&mut self, entity: TextEntity, from: (u32, usize)) {
        let (mut start, mut words) = (from.0, &self.text[from.1..]);
        if entity.kind != "pre" {
            let rest = words.trim_start();
            start += (words.chars().count() - rest.chars().count()) as u32;
            words = rest.trim_end();
        }
        let len = words.chars().count() as u32;
        if len > 0 {
            self.entities.push(TextEntity { start, len, ..entity });
        }
    }

    fn element(&mut self, node: &NodeRef, element: &ElementData) {
        match &*element.name.local {
            "strong" | "b" => self.marked_as("bold", None, node),
            "em" | "i" => self.marked_as("italic", None, node),
            "u" => self.marked_as("underline", None, node),
            "del" | "s" | "strike" => self.marked_as("strike", None, node),
            "code" if self.verbatim => self.inside(node),
            "code" => self.marked_as("code", None, node),
            "span" if attribute(element, "data-mx-spoiler").is_some() => self.marked_as("spoiler", None, node),
            "a" => self.link(node, attribute(element, "href").unwrap_or_default()),
            "img" => self.picture(element),
            "br" if self.verbatim => self.put('\n'),
            "br" => self.lines += 1,
            "hr" => {
                self.block(1);
                self.write("———");
                self.block(1);
            }
            "p" => {
                self.block(1);
                self.inside(node);
                self.block(2);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.block(1);
                self.marked_as("bold", None, node);
                self.block(1);
            }
            "blockquote" => {
                self.block(1);
                self.marked_as("quote", None, node);
                self.lines = self.lines.min(1);
                self.block(1);
            }
            "pre" => self.verbatim(node),
            "ul" => self.list(node, None),
            "ol" => {
                let first = attribute(element, "start").and_then(|start| start.parse().ok());
                self.list(node, Some(first.unwrap_or(1)));
            }
            "li" => self.item(node),
            "tr" => {
                self.block(1);
                self.cell = false;
                self.inside(node);
                self.block(1);
            }
            "td" | "th" => {
                if std::mem::replace(&mut self.cell, true) {
                    self.write(" | ");
                }
                self.inside(node);
            }
            "div" | "table" | "caption" | "details" | "summary" => {
                self.block(1);
                self.inside(node);
                self.block(1);
            }
            _ => self.inside(node),
        }
    }

    fn verbatim(&mut self, node: &NodeRef) {
        if self.verbatim {
            return self.inside(node);
        }
        self.block(1);
        self.go_on();
        let from = (self.length, self.text.len());
        self.verbatim = true;
        self.inside(node);
        self.verbatim = false;
        // The last line ends with the block.
        if self.text.len() > from.1 && self.text.ends_with('\n') {
            self.text.pop();
            self.length -= 1;
        }
        let code = node.children().find_map(|child| {
            let element = child.as_element().filter(|element| &*element.name.local == "code")?;
            attribute(element, "class")
        });
        let language = code.as_deref().and_then(|class| class.split_whitespace().next()?.strip_prefix("language-"));
        let value = language.filter(|language| !language.is_empty()).map(str::to_string);
        self.mark(TextEntity { kind: "pre".into(), value, ..Default::default() }, from);
        self.block(1);
    }

    fn list(&mut self, node: &NodeRef, first: Option<u32>) {
        self.block(1);
        self.lists.push(first);
        self.inside(node);
        self.lists.pop();
        self.block(1);
    }

    fn item(&mut self, node: &NodeRef) {
        self.block(1);
        self.go_on();
        let inner = self.lists.len().saturating_sub(1);
        let mark = match self.lists.last_mut() {
            Some(Some(number)) => {
                *number = number.saturating_add(1);
                format!("{}. ", *number - 1)
            }
            _ => "• ".to_string(),
        };
        (0..inner).for_each(|_| "  ".chars().for_each(|space| self.put(space)));
        mark.chars().for_each(|letter| self.put(letter));
        self.marked = Some(self.length);
        self.inside(node);
        self.lines = self.lines.min(1);
        self.marked = None;
        self.block(1);
    }

    fn link(&mut self, node: &NodeRef, address: String) {
        if let Some(user) = person(&address) {
            let from = (self.length, self.text.len());
            match (self.name)(&user) {
                Some(name) => {
                    self.go_on();
                    self.write(&format!("@{name}"));
                }
                // Bridges write there how the other network calls the person.
                None => self.inside(node),
            }
            return self.mark(TextEntity { kind: "mention".into(), value: Some(user), ..Default::default() }, from);
        }
        if ADDRESSES.iter().any(|start| address.starts_with(start)) {
            self.marked_as("link", Some(address), node);
        } else {
            self.inside(node);
        }
    }

    fn picture(&mut self, element: &ElementData) {
        let words = |name| attribute(element, name).filter(|words| !words.trim().is_empty());
        let address = attribute(element, "src").filter(|address| OwnedMxcUri::from(address.as_str()).is_valid());
        let emoji = address.filter(|_| attribute(element, "data-mx-emoticon").is_some());
        let Some(address) = emoji else {
            // One that is not an emoji is told by its description.
            return self.write(&words("alt").unwrap_or_default());
        };
        self.go_on();
        let from = (self.length, self.text.len());
        self.write(words("alt").or_else(|| words("title")).as_deref().unwrap_or(NAMELESS));
        let emoji = Some(format!("{CUSTOM}{address}"));
        self.mark(TextEntity { kind: "emoji".into(), emoji, ..Default::default() }, from);
    }
}

/// The formatting in the order of the text, with neighbours of a kind as one.
fn joined(mut entities: Vec<TextEntity>) -> Vec<TextEntity> {
    entities.sort_by(|a, b| a.start.cmp(&b.start).then(b.len.cmp(&a.len)));
    let mut joined: Vec<TextEntity> = Vec::new();
    // The last of each kind, which the next one may go on from.
    let mut last: HashMap<String, usize> = HashMap::new();
    for entity in entities {
        let single = matches!(entity.kind.as_str(), "mention" | "emoji" | "pre");
        let before = last.get(&entity.kind).map(|at| &mut joined[*at]);
        if let Some(before) = before.filter(|before| !single && before.value == entity.value)
            && entity.start <= before.start + before.len
        {
            before.len = before.len.max(entity.start + entity.len - before.start);
            continue;
        }
        last.insert(entity.kind.clone(), joined.len());
        joined.push(entity);
    }
    joined
}

/// Takes a number of letters off the front of a text.
pub fn without_front(text: &str, entities: Vec<TextEntity>, letters: usize) -> (String, Vec<TextEntity>) {
    let cut = letters as u32;
    let moved = entities.into_iter().filter_map(|entity| {
        let end = (entity.start + entity.len).checked_sub(cut).filter(|end| *end > 0)?;
        let start = entity.start.saturating_sub(cut);
        Some(TextEntity { start, len: end - start, ..entity })
    });
    (text.chars().skip(letters).collect(), moved.collect())
}

/// Moves the formatting of a text that has more letters before it now.
pub fn shifted(mut entities: Vec<TextEntity>, letters: usize) -> Vec<TextEntity> {
    entities.iter_mut().for_each(|entity| entity.start += letters as u32);
    entities
}

/// What a bridge calls the kinds of formatting.
fn bridged_name(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "bold" => "bold",
        "italic" => "italic",
        "underline" => "underline",
        "strike" => "strikethrough",
        "code" => "inline_code",
        "pre" => "code_block",
        "quote" => "blockquote",
        "spoiler" => "spoiler",
        "link" => "inline_link",
        "mention" => "user_link",
        "emoji" => "custom_emoji",
        _ => return None,
    })
}

/// A text with only the formatting that a network takes, given as its bridge
/// says it. The address of a link that is taken off stays after its words. A
/// bridge that says nothing of formatting is left to do what it can.
pub fn taken(body: &str, entities: &[TextEntity], levels: &HashMap<String, i8>) -> (String, Vec<TextEntity>) {
    let passes = |entity: &TextEntity| {
        let level = bridged_name(&entity.kind).map(|name| levels.get(name).copied().unwrap_or(0));
        levels.is_empty() || level.is_none_or(|level| level >= 1)
    };
    let mut letters: Vec<char> = body.chars().collect();
    let (mut kept, lost): (Vec<TextEntity>, Vec<TextEntity>) = entities.iter().cloned().partition(passes);
    let mut links: Vec<(usize, String)> = lost
        .into_iter()
        .filter(|entity| entity.kind == "link")
        .filter_map(|entity| {
            let (start, end) = range(&entity, letters.len());
            let address = entity.value.filter(|address| ADDRESSES.iter().any(|with| address.starts_with(with)))?;
            let said: String = letters[start..end].iter().collect();
            (start < end && said != address).then_some((end, format!(" ({address})")))
        })
        .collect();
    // From the last to the first, so that the places before stay true.
    links.sort_by_key(|(end, _)| std::cmp::Reverse(*end));
    for (at, address) in links {
        let more = address.chars().count() as u32;
        for entity in &mut kept {
            if entity.start as usize >= at {
                entity.start += more;
            } else if (entity.start + entity.len) as usize > at {
                entity.len += more;
            }
        }
        letters.splice(at..at, address.chars());
    }
    (letters.into_iter().collect(), kept)
}

/// The people a text mentions.
pub fn mentioned(entities: &[TextEntity]) -> impl Iterator<Item = &str> {
    let mentions = entities.iter().filter(|entity| entity.kind == "mention" && entity.len > 0);
    mentions.filter_map(|entity| entity.value.as_deref()).filter(|user| user.starts_with('@'))
}

/// The formatted form of a text, or nothing when it is a plain one.
pub fn to_html(body: &str, entities: &[TextEntity]) -> Option<String> {
    let letters: Vec<char> = body.chars().collect();
    let mut stretches: Vec<(usize, usize, String, &'static str)> = entities
        .iter()
        .filter_map(|entity| {
            let (start, end) = range(entity, letters.len());
            let words: String = letters[start..end].iter().collect();
            let (open, close) = tags(entity, &words)?;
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
                // A picture is there already, whatever is around it.
                if stretches[at].3 != PICTURE {
                    html.push_str(&stretches[at].2);
                }
                open.push(at);
            }
        }
        while stretches.get(next).is_some_and(|stretch| stretch.0 == place) {
            html.push_str(&stretches[next].2);
            open.push(next);
            next += 1;
        }
        let open_now = |close: &str| open.iter().any(|&at| stretches[at].3 == close);
        // A block starts and ends a line by itself.
        let beside = |stretch: &(usize, usize, String, &str)| {
            matches!(stretch.3, "</blockquote>" | "</code></pre>") && (stretch.1 == place || stretch.0 == place + 1)
        };
        match letters.get(place) {
            // The picture stands in place of the words.
            Some(_) if open_now(PICTURE) => {}
            Some('\n') if open_now("</code>") || open_now("</code></pre>") => html.push('\n'),
            Some('\n') if stretches.iter().any(beside) => {}
            Some('\n') => html.push_str("<br>"),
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

/// What the picture of an emoji ends with: it has nothing inside.
const PICTURE: &str = "";

/// The tags around some words that have a formatting.
fn tags(entity: &TextEntity, words: &str) -> Option<(String, &'static str)> {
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
        // The address itself is found in the text by whoever shows it.
        "link" if value != words && ADDRESSES.iter().any(|start| value.starts_with(start)) => {
            Some((format!("<a href=\"{}\">", escaped(value)), "</a>"))
        }
        "mention" => {
            let address = UserId::parse(value).ok()?.matrix_to_uri().to_string();
            Some((format!("<a href=\"{}\">", escaped(&address)), "</a>"))
        }
        "emoji" => {
            let address = entity.emoji.as_deref()?.strip_prefix(CUSTOM)?;
            let known = address.starts_with(ADDRESS) && OwnedMxcUri::from(address).is_valid();
            let (address, words) = (escaped(address), escaped(words));
            let tag =
                format!("<img data-mx-emoticon src=\"{address}\" alt=\"{words}\" title=\"{words}\" height=\"32\">");
            known.then_some((tag, PICTURE))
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

    /// Reads a text where only Ana has a name.
    fn read(html: &str) -> (String, Vec<TextEntity>) {
        from_html(html, &|user| (user == "@ana:x").then(|| "Ana 🌻".to_string())).unwrap()
    }

    #[test]
    fn html_is_read() {
        let e = entity;
        let pairs: Vec<(&str, &str, Vec<TextEntity>)> = vec![
            ("plain &amp; <x>simple</x>", "plain & simple", vec![]),
            ("<b>a</b> <strong>b</strong>", "a b", vec![e("bold", 0, 1), e("bold", 2, 1)]),
            ("<b>a <i>b</i></b>", "a b", vec![e("bold", 0, 3), e("italic", 2, 1)]),
            ("<i><b>ab</b></i>", "ab", vec![e("bold", 0, 2), e("italic", 0, 2)]),
            // Neighbours of a kind are one, and nothing is on nothing.
            ("<b>a</b><b>b</b><b></b><i> </i>c", "ab c", vec![e("bold", 0, 2)]),
            ("<u>a</u><del>b</del><s>c</s>", "abc", vec![e("underline", 0, 1), e("strike", 1, 2)]),
            ("x <code>a  b</code>", "x a b", vec![e("code", 2, 3)]),
            (
                "<pre><code class=\"language-rust\">fn a() {\n    b\n}\n</code></pre>after",
                "fn a() {\n    b\n}\nafter",
                vec![with("rust", e("pre", 0, 16))],
            ),
            ("<pre>a &lt; b</pre>", "a < b", vec![e("pre", 0, 5)]),
            ("say <span data-mx-spoiler>no</span>", "say no", vec![e("spoiler", 4, 2)]),
            ("say <span data-mx-spoiler=\"end\">no</span>", "say no", vec![e("spoiler", 4, 2)]),
            ("<a href=\"https://x.org/a\">here</a>", "here", vec![with("https://x.org/a", e("link", 0, 4))]),
            ("<a href=\"javascript:x\">here</a>", "here", vec![]),
            (
                "hi <a href=\"https://matrix.to/#/@ana:x\">ana</a>!",
                "hi @Ana 🌻!",
                vec![with("@ana:x", e("mention", 3, 6))],
            ),
            // What a bridge calls somebody stays.
            (
                "<a href=\"https://matrix.to/#/@whatsapp_52:x\">+52 55</a>",
                "+52 55",
                vec![with("@whatsapp_52:x", e("mention", 0, 6))],
            ),
            ("<a href=\"matrix:u/ana:x\">a</a>", "@Ana 🌻", vec![with("@ana:x", e("mention", 0, 6))]),
            // A room is no person.
            (
                "<a href=\"https://matrix.to/#/!r:x\">room</a>",
                "room",
                vec![with("https://matrix.to/#/!r:x", e("link", 0, 4))],
            ),
            // Letters are counted, not bytes: this emoji has two.
            ("❤️ <b>b</b>", "❤️ b", vec![e("bold", 3, 1)]),
            ("<p>one</p><p>two</p>", "one\n\ntwo", vec![]),
            ("<div>one</div><div>two<br>three</div>", "one\ntwo\nthree", vec![]),
            ("  a\n  b\t<br>\n c ", "a b\nc", vec![]),
            ("<h1>Title</h1>text", "Title\ntext", vec![e("bold", 0, 5)]),
            ("a<ul><li>b</li><li>c</li></ul>d", "a\n• b\n• c\nd", vec![]),
            ("<ol start=\"3\"><li>b</li><li><p>c</p></li></ol>", "3. b\n4. c", vec![]),
            ("<ul><li>a<ol><li>b</li></ol></li></ul>", "• a\n  1. b", vec![]),
            ("<blockquote><ul><li>a</li><li>b</li></ul></blockquote>c", "• a\n• b\nc", vec![e("quote", 0, 7)]),
            ("a<hr>b", "a\n———\nb", vec![]),
            ("<table><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table>", "a | b\n1 | 2", vec![]),
            ("<mx-reply><blockquote>old</blockquote></mx-reply>new", "new", vec![]),
            ("<script>x</script><style>y</style>z", "z", vec![]),
            // Broken: what can be read of it.
            ("<b>a<i>b</b>c</i> <", "abc <", vec![e("bold", 0, 2), e("italic", 1, 2)]),
            ("</b></p>a&nope;<b", "a&nope;", vec![]),
        ];
        for (html, text, entities) in pairs {
            let (read_text, read_entities) = read(html);
            assert_eq!(read_text, text, "{html}");
            assert_eq!(read_entities, entities, "{html}");
        }
    }

    #[test]
    fn a_long_or_deep_text_does_no_harm() {
        let name = |_: &str| None;
        assert_eq!(from_html(&"<b>".repeat(350_000), &name), None);
        assert_eq!(from_html(&"a".repeat(LONGEST + 1), &name), None);
        // As deep as it is read, and every tag goes when it is let go of.
        let deep = |tags: usize| format!("{}x{}", "<b>".repeat(tags), "</b>".repeat(tags));
        assert_eq!(from_html(&deep(20), &name).unwrap(), ("x".into(), vec![entity("bold", 0, 1)]));
        assert!(from_html(&"<div>".repeat(MOST_TAGS), &name).is_some());
        assert!(from_html(&"<ul><li>".repeat(MOST_TAGS / 2), &name).is_some());
    }

    #[test]
    fn a_custom_emoji_is_an_entity_with_its_picture() {
        let emoji = |start, len| TextEntity { emoji: Some("emoji:mxc://x/cat".into()), ..entity("emoji", start, len) };
        let tag = |more: &str| format!("a <img data-mx-emoticon src=\"mxc://x/cat\" height=\"32\" {more}> b");
        assert_eq!(read(&tag("alt=\":cat:\" title=\"x\"")), ("a :cat: b".into(), vec![emoji(2, 5)]));
        assert_eq!(read(&tag("title=\":cat:\"")), ("a :cat: b".into(), vec![emoji(2, 5)]));
        assert_eq!(read(&tag("")), ("a \u{fffd} b".into(), vec![emoji(2, 1)]));
        // It is written as it is read.
        let html = to_html("a :cat: b", &[emoji(2, 5)]).unwrap();
        assert!(html.contains("<img data-mx-emoticon src=\"mxc://x/cat\" alt=\":cat:\""), "{html}");
        assert_eq!(read(&html), ("a :cat: b".into(), vec![emoji(2, 5)]));
        // Once, whatever ends in the middle of it.
        let html = to_html("a :cat: b", &[entity("bold", 0, 4), emoji(2, 5)]).unwrap();
        assert_eq!(html.matches("<img").count(), 1, "{html}");
        // Of one without an address, the words are left.
        let nameless = TextEntity { emoji: Some("emoji:123".into()), ..entity("emoji", 0, 1) };
        assert_eq!(to_html("🐈", &[nameless]), None);
    }

    #[test]
    fn an_ordinary_image_in_a_text_is_not_an_emoji() {
        assert_eq!(read("a <img src=\"mxc://x/a\" alt=\"photo\"> b"), ("a photo b".into(), vec![]));
        assert_eq!(read("a <img src=\"mxc://x/a\"> b"), ("a b".into(), vec![]));
        let elsewhere = "a <img data-mx-emoticon src=\"https://x.org/a.png\" alt=\"photo\"> b";
        assert_eq!(read(elsewhere), ("a photo b".into(), vec![]));
    }

    #[test]
    fn round_trip() {
        let text = "Hi @Ana 🌻: bold ❤️ and more\nsecond line";
        let place = |words: &str| {
            let start = text.find(words).unwrap();
            (text[..start].chars().count() as u32, words.chars().count() as u32)
        };
        let of = |kind: &str, words: &str| entity(kind, place(words).0, place(words).1);
        let kinds = ["bold", "italic", "underline", "strike", "code", "spoiler"];
        let mut all: Vec<Vec<TextEntity>> = kinds.iter().map(|kind| vec![of(kind, "bold ❤️ and")]).collect();
        all.push(vec![with("@ana:x", of("mention", "@Ana 🌻"))]);
        all.push(vec![with("https://x.org/?a=1&b=\"2\"", of("link", "more"))]);
        all.push(vec![of("quote", "second line")]);
        all.push(vec![with("rust", of("pre", "second line"))]);
        all.push(vec![of("bold", "bold ❤️ and more"), of("italic", "❤️"), of("quote", "second line")]);
        for entities in all {
            let html = to_html(text, &entities).unwrap();
            assert_eq!(read(&html), (text.to_string(), entities), "{html}");
        }
        // Across each other they come back in more pieces, on the same words.
        let html = to_html("abcdef", &[entity("bold", 0, 4), entity("italic", 2, 4)]).unwrap();
        assert_eq!(read(&html), ("abcdef".into(), vec![entity("bold", 0, 4), entity("italic", 2, 4)]));
        let html = to_html("a\nb", &[entity("pre", 0, 3)]).unwrap();
        assert_eq!(read(&html), ("a\nb".into(), vec![entity("pre", 0, 3)]));
    }

    #[test]
    fn formatting_the_bridge_drops_is_removed() {
        let levels = |levels: &[(&str, i8)]| levels.iter().map(|(name, level)| (name.to_string(), *level)).collect();
        let link = with("https://x.org", entity("link", 0, 4));
        let all = [entity("bold", 0, 4), link.clone(), entity("italic", 5, 3), with("@ana:x", entity("mention", 9, 3))];
        // It says nothing of formatting, so nothing is taken off.
        assert_eq!(taken("here you Ana", &all, &HashMap::new()), ("here you Ana".into(), all.to_vec()));
        let (body, kept) = taken("here you Ana", &all, &levels(&[("bold", 2), ("user_link", 1), ("other", 2)]));
        assert_eq!(body, "here (https://x.org) you Ana");
        assert_eq!(kept, [entity("bold", 0, 4), with("@ana:x", entity("mention", 25, 3))]);
        // An address that is its own words is not told twice.
        let own = with("https://x.org", entity("link", 0, 13));
        assert_eq!(taken("https://x.org", &[own], &levels(&[("bold", 2)])), ("https://x.org".into(), vec![]));
        let entities = [entity("bold", 0, 5), with("https://x.org", entity("link", 2, 1))];
        let around = taken("a b c", &entities, &levels(&[("bold", 1), ("inline_link", 0)]));
        assert_eq!(around, ("a b (https://x.org) c".into(), vec![entity("bold", 0, 21)]));
    }

    #[test]
    fn letters_before_a_text_move_its_formatting() {
        let entities = vec![entity("bold", 0, 3), entity("italic", 4, 2), entity("code", 0, 9)];
        let (text, moved) = without_front("Bot: hello", entities, 5);
        assert_eq!((text.as_str(), moved), ("hello", vec![entity("italic", 0, 1), entity("code", 0, 4)]));
        assert_eq!(shifted(vec![entity("bold", 1, 2)], 4), [entity("bold", 5, 2)]);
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
