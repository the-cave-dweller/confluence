//! What the links in a conversation look like. The service is asked for the
//! first link of each text, once, and only while the user wants to know: the
//! site learns of it. Nothing here knows of widgets.

use std::collections::HashMap;

use confluence_core::model::*;

use crate::links;

/// What a link looks like, and how large its picture is, if it can be shown.
#[derive(Clone, PartialEq, Debug)]
pub struct Card {
    pub preview: LinkPreview,
    pub picture: Option<(u32, u32)>,
}

/// What is known of the links that were seen since the program began.
#[derive(Default)]
pub struct Previews {
    wanted: bool,
    /// The links that were asked for, and what came of it.
    asked: HashMap<String, Option<Card>>,
}

/// The link of a message that is shown under it: the first one of its text.
pub fn link_of(m: &Message) -> Option<&str> {
    let Content::Text { body } = &m.content else { return None };
    links::find(body).into_iter().next().map(|at| &body[at])
}

/// Whether there is anything to show: the name of a site alone tells no more
/// than the link does.
fn says_something(card: &Card) -> bool {
    let there = |text: &Option<String>| text.as_deref().is_some_and(|text| !text.trim().is_empty());
    there(&card.preview.title) || there(&card.preview.description) || card.picture.is_some()
}

impl Previews {
    /// Whether the user wants them. Says whether that is news.
    pub fn want(&mut self, wanted: bool) -> bool {
        std::mem::replace(&mut self.wanted, wanted) != wanted
    }

    pub fn are_wanted(&self) -> bool {
        self.wanted
    }

    /// The links of these messages, which are on screen, that nobody asked for
    /// yet. They count as asked for from now on, whatever comes of it.
    pub fn ask<'a>(&mut self, seen: impl Iterator<Item = &'a Message>) -> Vec<String> {
        if !self.wanted {
            return Vec::new();
        }
        let new = seen.filter_map(link_of).filter(|link| {
            let new = !self.asked.contains_key(*link);
            if new {
                self.asked.insert(link.to_string(), None);
            }
            new
        });
        new.map(str::to_string).collect()
    }

    /// The answer for a link. Says whether there is something to show.
    pub fn came(&mut self, link: &str, card: Card) -> bool {
        let shows = says_something(&card);
        if shows {
            self.asked.insert(link.to_string(), Some(card));
        }
        shows
    }

    /// What to show under a message.
    pub fn card_of(&self, m: &Message) -> Option<&Card> {
        if !self.wanted {
            return None;
        }
        self.asked.get(link_of(m)?)?.as_ref()
    }

    /// Whether a message has something under it while they are wanted.
    pub fn is_known(&self, m: &Message) -> bool {
        link_of(m).is_some_and(|link| self.asked.get(link).is_some_and(Option::is_some))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(body: &str) -> Message {
        Message { content: Content::Text { body: body.into() }, ..Default::default() }
    }

    fn card(title: &str) -> Card {
        Card { preview: LinkPreview { title: Some(title.into()), ..Default::default() }, picture: None }
    }

    #[test]
    fn the_first_link_of_a_text_is_the_one_that_is_shown() {
        assert_eq!(link_of(&text("Look: https://a.example/x, and http://b.example.")), Some("https://a.example/x"));
        assert_eq!(link_of(&text("(http://b.example) https://a.example")), Some("http://b.example"));
        for body in ["", "No link", "example.org", "ftp://a.example", "mailto:ana@a.example", "javascript:alert(1)"] {
            assert_eq!(link_of(&text(body)), None, "{body}");
        }
        // Only what somebody wrote as a message, and not what stands with a
        // picture or tells of something.
        let with_picture = Media { kind: MediaKind::Image, caption: Some("https://a.example".into()), ..Default::default() };
        for content in [Content::Media(with_picture), Content::Notice { body: "https://a.example".into() }, Content::Deleted] {
            assert_eq!(link_of(&Message { content, ..Default::default() }), None);
        }
    }

    #[test]
    fn a_link_is_asked_for_once() {
        let mut previews = Previews::default();
        previews.want(true);
        let seen = [text("https://a.example"), text("https://a.example and https://c.example"), text("Hello"), text("See https://b.example!")];
        assert_eq!(previews.ask(seen.iter()), ["https://a.example", "https://b.example"]);
        // Neither while the answer is on its way, nor after it, nor when there
        // was nothing to tell.
        assert!(previews.ask(seen.iter()).is_empty());
        assert!(previews.came("https://a.example", card("A")));
        assert!(!previews.came("https://b.example", card(" ")));
        assert!(previews.ask(seen.iter()).is_empty());
        assert_eq!(previews.card_of(&seen[1]), Some(&card("A")));
        assert_eq!(previews.card_of(&seen[3]), None);
        assert!(previews.is_known(&seen[0]) && !previews.is_known(&seen[2]) && !previews.is_known(&seen[3]));
    }

    #[test]
    fn nothing_is_asked_nor_shown_while_the_user_does_not_want_it() {
        let mut previews = Previews::default();
        let m = text("https://a.example");
        assert!(previews.ask([&m].into_iter()).is_empty());
        assert!(previews.want(true) && !previews.want(true));
        assert_eq!(previews.ask([&m].into_iter()), ["https://a.example"]);
        assert!(previews.came("https://a.example", card("A")));
        assert!(previews.want(false));
        assert_eq!(previews.card_of(&m), None);
        assert!(previews.ask([&text("https://b.example")].into_iter()).is_empty());
        // What is known already comes back without asking.
        assert!(previews.want(true));
        assert!(previews.card_of(&m).is_some() && previews.ask([&m].into_iter()).is_empty());
    }

    #[test]
    fn a_card_that_says_nothing_is_none() {
        let with = |preview: LinkPreview, picture| says_something(&Card { preview, picture });
        let site = LinkPreview { url: "https://a.example".into(), site: Some("A".into()), ..Default::default() };
        assert!(!with(site.clone(), None));
        assert!(with(site.clone(), Some((800, 418))));
        assert!(with(LinkPreview { description: Some("All of it".into()), ..site.clone() }, None));
        assert!(!with(LinkPreview { title: Some(String::new()), ..site }, None));
    }
}
