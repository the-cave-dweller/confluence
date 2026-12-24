//! Going back through a list the service gives newest first, a page at a
//! time: what was found, and the media of a conversation.

use confluence_core::model::{Message, Timestamp};

/// Messages in a page of media, and in one of what was found.
pub const MEDIA: u32 = 60;
pub const FOUND: u32 = 30;

/// Where the next page starts: before this message.
type From = (Option<Timestamp>, Option<String>);

/// How far back a list has been read.
#[derive(Default)]
pub struct Back {
    /// The last message received. Several can share its time, so that alone
    /// does not say where to go on.
    last: Option<(Timestamp, String)>,
    /// There is nothing older.
    ended: bool,
    asking: bool,
}

impl Back {
    /// Goes on from a message that is here already, the oldest one.
    pub fn before(m: Option<&Message>) -> Back {
        Back { last: m.map(|m| (m.ts, m.id.clone())), ..Back::default() }
    }

    /// Where to start the next page. Nothing while one is on its way, and
    /// after the last one.
    pub fn ask(&mut self) -> Option<From> {
        if self.ended || self.asking {
            return None;
        }
        self.asking = true;
        let last = self.last.clone();
        Some((last.as_ref().map(|last| last.0), last.map(|last| last.1)))
    }

    /// A page came, the newest first.
    pub fn took(&mut self, page: &[Message], more: bool) {
        self.asking = false;
        if let Some(m) = page.last() {
            self.last = Some((m.ts, m.id.clone()));
        }
        // An empty page would be asked for again without end.
        self.ended = !more || page.is_empty();
    }

    /// The page did not come, and can be asked for again.
    pub fn failed(&mut self) {
        self.asking = false;
    }

    pub fn end(&mut self) {
        (self.asking, self.ended) = (false, true);
    }

    pub fn is_ended(&self) -> bool {
        self.ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, ts: Timestamp) -> Message {
        Message { id: id.into(), ts, ..Default::default() }
    }

    #[test]
    fn a_page_goes_on_before_the_last_message_received() {
        let mut back = Back::default();
        assert_eq!(back.ask(), Some((None, None)));
        // One at a time.
        assert_eq!(back.ask(), None);
        // The last two came within one second: the id tells them apart.
        back.took(&[message("c", 30), message("b", 20), message("a", 20)], true);
        assert_eq!(back.ask(), Some((Some(20), Some("a".into()))));
        back.failed();
        assert_eq!(back.ask(), Some((Some(20), Some("a".into()))));
        back.took(&[message("0", 10)], false);
        assert!(back.is_ended());
        assert_eq!(back.ask(), None);
    }

    #[test]
    fn it_ends_with_an_empty_page_whatever_the_service_says() {
        let mut back = Back::before(Some(&message("a", 20)));
        assert_eq!(back.ask(), Some((Some(20), Some("a".into()))));
        back.took(&[], true);
        assert_eq!(back.ask(), None);
    }
}
