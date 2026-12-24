//! How WhatsApp writes the formatting of a text, and the people it names, into
//! the text itself: read here, written by `outgoing::to_marks`.

use std::collections::HashMap;
use std::ops::Range;

use confluence_core::model::TextEntity;

/// The marks around a stretch of words, and what they make of it.
const AROUND: [(char, &str); 3] = [('*', "bold"), ('_', "italic"), ('~', "strike")];
const BLOCK: [char; 3] = ['`'; 3];

/// Somebody or something a text names by an address.
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    /// How the text spells it, after the `@`.
    pub wrote: String,
    pub name: String,
    /// What the name leads to.
    pub value: String,
}

/// A text while its marks are looked for. Places are those of the characters.
struct Reading {
    chars: Vec<char>,
    /// Characters that are only marks.
    marks: Vec<bool>,
    /// Characters that are what they are, whatever is among them.
    plain: Vec<bool>,
    /// The innermost stretch between two marks each character is in, or 0.
    nest: Vec<usize>,
    found: Vec<(Range<usize>, &'static str)>,
}

impl Reading {
    fn letter(&self, at: Option<usize>) -> bool {
        at.and_then(|at| self.chars.get(at)).is_some_and(|c| c.is_alphanumeric())
    }

    /// Whether marks around `inside` are not within a word.
    fn stands_alone(&self, inside: &Range<usize>, width: usize) -> bool {
        !self.letter(inside.start.checked_sub(width + 1)) && !self.letter(Some(inside.end + width))
    }

    fn is_blank(&self, inside: &Range<usize>) -> bool {
        self.chars[inside.clone()].iter().all(|c| c.is_whitespace())
    }

    fn take(&mut self, inside: Range<usize>, width: usize, kind: &'static str) {
        self.marks[inside.start - width..inside.start].fill(true);
        self.marks[inside.end..inside.end + width].fill(true);
        self.found.push((inside, kind));
    }

    fn block_at(&self, from: usize) -> Option<usize> {
        (from..self.chars.len().saturating_sub(2)).find(|at| self.chars[*at..*at + 3] == BLOCK)
    }

    /// What is between three back quotes, over as many lines as it has.
    fn blocks(&mut self) {
        let mut at = 0;
        while let Some(open) = self.block_at(at) {
            let Some(close) = self.block_at(open + 3) else { return };
            let mut inside = open + 3..close;
            if self.is_blank(&inside) || !self.stands_alone(&inside, 3) {
                at = open + 3;
                continue;
            }
            self.plain[open..close + 3].fill(true);
            // The marks are often on lines of their own.
            if self.chars[inside.start] == '\n' {
                self.marks[inside.start] = true;
                inside.start += 1;
            }
            if self.chars[inside.end - 1] == '\n' {
                inside.end -= 1;
                self.marks[inside.end] = true;
            }
            self.marks[open..open + 3].fill(true);
            self.marks[close..close + 3].fill(true);
            self.found.push((inside, "pre"));
            at = close + 3;
        }
    }

    /// The lines of the text that no block goes over.
    fn lines(&self) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let mut start = 0;
        for at in 0..=self.chars.len() {
            if at == self.chars.len() || (self.chars[at] == '\n' && !self.plain[at]) {
                lines.push(start..at);
                start = at + 1;
            }
        }
        lines
    }

    /// Lines that begin as a quote; those next to each other are one.
    fn quotes(&mut self, lines: &[Range<usize>]) {
        let mut open: Option<Range<usize>> = None;
        for line in lines {
            let is_quote = line.len() > 2 && self.chars[line.start..].starts_with(&['>', ' ']) && !self.plain[line.start];
            if !is_quote {
                self.found.extend(open.take().map(|place| (place, "quote")));
                continue;
            }
            self.marks[line.start..line.start + 2].fill(true);
            open = Some(open.map_or(line.start + 2, |place| place.start)..line.end);
        }
        self.found.extend(open.map(|place| (place, "quote")));
    }

    fn code(&mut self, line: &Range<usize>) {
        let mut at = line.start;
        while at < line.end {
            let is_mark = |r: &Self, at: usize| r.chars[at] == '`' && !r.plain[at];
            if !is_mark(self, at) {
                at += 1;
                continue;
            }
            let Some(close) = (at + 1..line.end).find(|end| is_mark(self, *end)) else { return };
            let inside = at + 1..close;
            if self.is_blank(&inside) || !self.stands_alone(&inside, 1) {
                at += 1;
                continue;
            }
            self.plain[at..=close].fill(true);
            self.take(inside, 1, "code");
            at = close + 1;
        }
    }

    /// The addresses of pages, which may have any of the marks in them.
    fn links(&mut self, line: &Range<usize>) {
        let mut at = line.start;
        while at < line.end {
            let word = at..(at..line.end).find(|i| self.chars[*i].is_whitespace()).unwrap_or(line.end);
            at = word.end + 1;
            let text: String = self.chars[word.clone()].iter().collect();
            let Some(address) = ["https://", "http://"].iter().find_map(|start| text.find(start)) else { continue };
            let start = word.start + text[..address].chars().count();
            let is_mark = |c: &char| AROUND.iter().any(|(mark, _)| mark == c);
            let end = word.end - self.chars[start..word.end].iter().rev().take_while(|c| is_mark(c)).count();
            self.plain[start..end].fill(true);
        }
    }

    /// Finds what is between two of these marks: from each one to the next that
    /// can close it.
    fn around(&mut self, line: &Range<usize>, mark: char, kind: &'static str) {
        let closed = self.closed(line, mark);
        let mut at = line.start;
        while at < line.end {
            let Some(end) = closed[at - line.start] else {
                at += 1;
                continue;
            };
            let (outside, this) = (self.nest[at], self.found.len() + 1);
            self.nest[at + 1..end].iter_mut().filter(|nest| **nest == outside).for_each(|nest| *nest = this);
            self.take(at + 1..end, 1, kind);
            at = end + 1;
        }
    }

    /// Where the stretch ends that a mark at each place of a line opens. The
    /// line is gone over once, from its end: whoever wrote it may have put any
    /// number of marks in it.
    fn closed(&self, line: &Range<usize>, mark: char) -> Vec<Option<usize>> {
        let is_mark = |at: usize| self.chars[at] == mark && !self.plain[at];
        let solid = |at: usize| self.chars[at] != mark && !self.chars[at].is_whitespace();
        let mut closed = vec![None; line.len()];
        // The next mark that can close a stretch, of those that are in the same
        // others: a stretch does not hold only one end of another.
        let mut next: HashMap<usize, usize> = HashMap::new();
        for at in line.clone().rev() {
            // There is something between the two.
            let end = at + 2;
            if end < line.end && is_mark(end) && solid(end - 1) && !self.letter(Some(end + 1)) {
                next.insert(self.nest[end], end);
            }
            if is_mark(at) && !self.letter(at.checked_sub(1)) {
                closed[at - line.start] = next.get(&self.nest[at]).copied().filter(|_| solid(at + 1));
            }
        }
        closed
    }

    fn done(self) -> (String, Vec<TextEntity>) {
        let mut places = Places::default();
        for (at, c) in self.chars.iter().enumerate() {
            places.next();
            if !self.marks[at] {
                places.write(*c);
            }
        }
        places.next();
        let entities = self.found.into_iter().map(|(place, kind)| TextEntity {
            start: place.start as u32,
            len: place.len() as u32,
            kind: kind.into(),
            ..TextEntity::default()
        });
        let entities = places.moved(entities.collect());
        (places.text, entities)
    }
}

/// A text written anew, and where each of its places went.
#[derive(Default)]
struct Places {
    text: String,
    len: u32,
    now_at: Vec<u32>,
}

impl Places {
    /// The next place of the old text is here.
    fn next(&mut self) {
        self.now_at.push(self.len);
    }

    fn write(&mut self, c: char) {
        self.text.push(c);
        self.len += 1;
    }

    /// Moves what was found in the old text, in the order it is in.
    fn moved(&self, entities: Vec<TextEntity>) -> Vec<TextEntity> {
        let at = |place: u32| self.now_at.get(place as usize).copied().unwrap_or(self.len);
        let mut moved: Vec<TextEntity> = entities
            .into_iter()
            .map(|e| TextEntity { start: at(e.start), len: at(e.start + e.len) - at(e.start), ..e })
            .filter(|e| e.len > 0)
            .collect();
        moved.sort_by_key(|e| (e.start, std::cmp::Reverse(e.len)));
        moved
    }
}

/// Takes the marks out of a text as WhatsApp has it.
pub fn from_marks(text: &str) -> (String, Vec<TextEntity>) {
    let chars: Vec<char> = text.chars().collect();
    let (marks, plain, nest) = (vec![false; chars.len()], vec![false; chars.len()], vec![0; chars.len()]);
    let mut reading = Reading { chars, marks, plain, nest, found: Vec::new() };
    reading.blocks();
    let lines = reading.lines();
    reading.quotes(&lines);
    for line in &lines {
        reading.code(line);
        reading.links(line);
        for (mark, kind) in AROUND {
            reading.around(line, mark, kind);
        }
    }
    reading.done()
}

/// Puts names where a text has addresses, and moves its formatting with them.
/// `all`: the text calls everybody, by whatever word its writer has for that.
pub fn name_mentions(text: &str, entities: Vec<TextEntity>, named: &[Named], all: bool) -> (String, Vec<TextEntity>) {
    let chars: Vec<char> = text.chars().collect();
    let wrote: Vec<(Vec<char>, &Named)> = named.iter().map(|n| (n.wrote.chars().collect(), n)).collect();
    let digit = |at: usize| chars.get(at).is_some_and(|c| c.is_ascii_digit());
    let mut places = Places::default();
    let (mut found, mut everybody) = (Vec::new(), None);
    let mut at = 0;
    while at < chars.len() {
        places.next();
        if chars[at] != '@' {
            places.write(chars[at]);
            at += 1;
            continue;
        }
        let rest = &chars[at + 1..];
        let fits = |(wrote, _): &&(Vec<char>, &Named)| {
            !wrote.is_empty() && rest.starts_with(wrote) && !digit(at + 1 + wrote.len())
        };
        let Some((wrote, who)) = wrote.iter().filter(fits).max_by_key(|(wrote, _)| wrote.len()) else {
            let word = rest.iter().take_while(|c| c.is_alphabetic()).count();
            if all && word > 0 && !at.checked_sub(1).is_some_and(|before| chars[before].is_alphanumeric()) {
                // Everybody has one name here, which may not be the only word
                // with this sign.
                let said: String = rest[..word].iter().collect();
                if everybody.is_none() || said.eq_ignore_ascii_case("all") {
                    everybody = Some((places.len, word as u32 + 1));
                }
            }
            places.write('@');
            at += 1;
            continue;
        };
        let start = places.len;
        places.write('@');
        who.name.chars().for_each(|c| places.write(c));
        found.push((start, places.len - start, who.value.clone()));
        // What was inside the address is at the end of the name.
        wrote.iter().for_each(|_| places.next());
        at += 1 + wrote.len();
    }
    places.next();
    let mut entities = places.moved(entities);
    let everybody = everybody.map(|(start, len)| (start, len, "all".to_string()));
    entities.extend(found.into_iter().chain(everybody).map(|(start, len, value)| TextEntity {
        start,
        len,
        kind: "mention".into(),
        value: Some(value),
        ..TextEntity::default()
    }));
    entities.sort_by_key(|e| (e.start, std::cmp::Reverse(e.len)));
    (places.text, entities)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outgoing::to_marks;

    /// The text without its marks, and each entity with its words.
    fn read(text: &str) -> (String, Vec<(String, String)>) {
        let (text, entities) = from_marks(text);
        let words = |e: &TextEntity| text.chars().skip(e.start as usize).take(e.len as usize).collect::<String>();
        let entities = entities.iter().map(|e| (e.kind.clone(), words(e))).collect();
        (text, entities)
    }

    fn check(marked: &str, text: &str, entities: &[(&str, &str)]) {
        let entities: Vec<_> = entities.iter().map(|(kind, words)| (kind.to_string(), words.to_string())).collect();
        assert_eq!(read(marked), (text.to_string(), entities), "{marked}");
    }

    #[test]
    fn marks_become_entities() {
        check("a *b c* d", "a b c d", &[("bold", "b c")]);
        check("_é_, ~no~ `x*y*`", "é, no x*y*", &[("italic", "é"), ("strike", "no"), ("code", "x*y*")]);
        check("*_both_*", "both", &[("bold", "both"), ("italic", "both")]);
        check("👍 (*yes*)!", "👍 (yes)!", &[("bold", "yes")]);
        // Each line on its own.
        check("*one\ntwo*", "*one\ntwo*", &[]);
        check("*one*\n*two*", "one\ntwo", &[("bold", "one"), ("bold", "two")]);
        check("```\nlet *a*;\n\nb\n```\nend", "let *a*;\n\nb\nend", &[("pre", "let *a*;\n\nb")]);
        check("say ```ls``` now", "say ls now", &[("pre", "ls")]);
        check("> *a*\n> b\nc", "a\nb\nc", &[("quote", "a\nb"), ("bold", "a")]);
        // Lists stay as they were written.
        check("- one\n* two\n1. three", "- one\n* two\n1. three", &[]);
    }

    #[test]
    fn marks_inside_words_stay() {
        for text in
            ["snake_case_name", "2*3*4", "a * b * c", "* a*", "**", "_ _", "~~", "``````", "`", "```a", ">a", "> ", "x*"]
        {
            check(text, text, &[]);
        }
        check("https://x.org/_a_/*b* *c*", "https://x.org/_a_/*b* c", &[("bold", "c")]);
        check("*https://x.org/a_b_*", "https://x.org/a_b_", &[("bold", "https://x.org/a_b_")]);
        // One that crosses another one is only a character.
        check("*a _b* c_", "a _b c_", &[("bold", "a _b")]);
        check("*a ~*.~", "a ~.~", &[("bold", "a ~")]);
        check("*a _b* c _d_", "a _b c d", &[("bold", "a _b"), ("italic", "d")]);
        check("~*a _b* c_~", "a _b c_", &[("strike", "a _b c_"), ("bold", "a _b")]);
    }

    /// Anybody can write such a line, and the messages after it wait.
    #[test]
    fn a_long_line_of_marks_is_read_at_once() {
        for piece in ["*a _b* *c d_* ", "*a _b ~c ", "*_~a~_* ", "`a ", "```a", "> *a\n"] {
            let line: String = piece.chars().cycle().take(65_536).collect();
            let begun = std::time::Instant::now();
            let (text, _) = from_marks(&line);
            assert!(!text.is_empty() && begun.elapsed().as_secs() < 5, "{piece}: {:?}", begun.elapsed());
        }
        assert_eq!(from_marks(&"*a _b* *c d_* ".repeat(4)).1.len(), 8);
    }

    #[test]
    fn marks_round_trip() {
        for text in ["a *b* _c_ ~d~", "*a _b_ c*", "`x` ```y\nz```", "> a\n> b *c*\nd", "👍 *é* `*`"] {
            let (plain, entities) = from_marks(text);
            assert_eq!(to_marks(&plain, &entities), text);
        }
    }

    fn named(wrote: &str, name: &str) -> Named {
        Named { wrote: wrote.into(), name: name.into(), value: format!("{wrote}@lid") }
    }

    fn mentions(text: &str, named: &[Named], all: bool) -> (String, Vec<(String, u32, u32)>) {
        let (text, entities) = from_marks(text);
        let (text, entities) = name_mentions(&text, entities, named, all);
        (text, entities.into_iter().map(|e| (e.value.unwrap_or(e.kind), e.start, e.len)).collect())
    }

    #[test]
    fn mention_entity_moves_with_the_name() {
        let people = [named("5512", "Ana_María"), named("55", "Luis")];
        let (text, found) = mentions("*hi* @5512 and *@55*: _ok_", &people, false);
        assert_eq!(text, "hi @Ana_María and @Luis: ok");
        let expected = [("bold", 0, 2), ("5512@lid", 3, 10), ("bold", 18, 5), ("55@lid", 18, 5), ("italic", 25, 2)];
        assert_eq!(found, expected.map(|(what, start, len)| (what.to_string(), start, len)));
        // A longer number is another one.
        assert_eq!(mentions("@551 a@5512", &people, false).0, "@551 a@Ana_María");
        // Everybody, by the name the writer's phone has for them.
        let all = |text| mentions(text, &people, true).1;
        assert_eq!(all("@55 @all go"), [("55@lid".into(), 0, 5), ("all".into(), 6, 4)]);
        assert_eq!(all("x@y.org, @todos"), [("all".into(), 9, 6)]);
        assert!(mentions("@all", &people, false).1.is_empty());
    }
}
