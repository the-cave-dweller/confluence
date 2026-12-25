//! Who wrote what: which bubbles belong together because one person sent them
//! one after the other, and the colour each person has. Nothing here knows of
//! widgets.

use std::ops::Range;

use confluence_core::model::*;

use crate::bubbles::day_of;

/// Two bubbles with this much time between them do not belong together.
const PAUSE: Timestamp = 5 * 60 * 1000;
/// How many colours there are for names.
pub const COLORS: usize = 8;

/// The place of a bubble among those that belong together.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// It is the only one.
    Single,
    First,
    Middle,
    Last,
}

impl Place {
    /// Whether none that belongs with it comes before it.
    pub fn begins(self) -> bool {
        matches!(self, Place::Single | Place::First)
    }

    /// Whether none that belongs with it comes after it.
    pub fn ends(self) -> bool {
        matches!(self, Place::Single | Place::Last)
    }

    /// The style class of a bubble there.
    pub fn class(self) -> &'static str {
        match self {
            Place::Single => "single",
            Place::First => "first",
            Place::Middle => "middle",
            Place::Last => "last",
        }
    }
}

/// Whether a message is a line of its own, without a bubble.
fn is_line(m: &Message) -> bool {
    matches!(m.content, Content::Notice { .. } | Content::Call { .. })
}

/// Whether a bubble goes on with what the one right before it began: `before`
/// is the last message of that one, and `m` the first of this one.
fn goes_on(before: &Message, m: &Message) -> bool {
    // What goes out may not say yet who sends it.
    let same = before.outgoing == m.outgoing && (m.outgoing || before.sender == m.sender);
    same && !is_line(before) && !is_line(m) && before.ts.abs_diff(m.ts) < PAUSE as u64 && day_of(before.ts) == day_of(m.ts)
}

/// The place of each bubble of a list. `runs` are the messages that share one,
/// as `album::runs` tells, and over the bubble of the one at `strip`, if any, it
/// is said that the new ones begin.
pub fn places(messages: &[&Message], runs: &[Range<usize>], strip: Option<usize>) -> Vec<Place> {
    let parted = |run: &Range<usize>| strip.is_some_and(|at| run.contains(&at));
    let goes_on: Vec<bool> =
        runs.windows(2).map(|two| !parted(&two[1]) && goes_on(messages[two[0].end - 1], messages[two[1].start])).collect();
    (0..runs.len())
        .map(|at| match (at > 0 && goes_on[at - 1], goes_on.get(at) == Some(&true)) {
            (false, false) => Place::Single,
            (false, true) => Place::First,
            (true, true) => Place::Middle,
            (true, false) => Place::Last,
        })
        .collect()
}

/// The colour of the name of somebody, by their address: a name can change,
/// and two people may have the same one.
fn color_of(sender: &str) -> usize {
    let hash = sender.bytes().fold(0x811c_9dc5_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    // The low bits alone hardly tell two addresses apart.
    hash.to_ne_bytes().into_iter().fold(0, |all, byte| all ^ usize::from(byte)) % COLORS
}

/// The style class with that colour.
pub fn class_of(sender: &str) -> String {
    format!("sender-{}", color_of(sender))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::album;

    const MINUTE: Timestamp = 60 * 1000;

    fn text(sender: &str, ts: Timestamp) -> Message {
        Message { sender: sender.into(), ts, content: Content::Text { body: "x".into() }, ..Default::default() }
    }

    fn part(sender: &str, ts: Timestamp, album: &str) -> Message {
        let content = Content::Media(Media { kind: MediaKind::Image, ..Default::default() });
        Message { album: Some(album.into()), content, ..text(sender, ts) }
    }

    fn places_of(messages: &[Message]) -> Vec<Place> {
        places_with(messages, None)
    }

    fn places_with(messages: &[Message], strip: Option<usize>) -> Vec<Place> {
        let all: Vec<&Message> = messages.iter().collect();
        places(&all, &album::runs(&all), strip)
    }

    /// Where some day begins, wherever this runs.
    fn midnight() -> Timestamp {
        (0..96).map(|quarter| (400 * 24 * 60 + quarter * 15) * MINUTE).find(|ts| day_of(ts - 1000) != day_of(*ts)).unwrap()
    }

    fn noon() -> Timestamp {
        midnight() + 12 * 60 * MINUTE
    }

    #[test]
    fn what_one_person_sends_in_a_row_belongs_together() {
        use Place::*;
        assert!(places_of(&[]).is_empty());
        let t = noon();
        assert_eq!(places_of(&[text("ana", t)]), [Single]);
        assert_eq!(places_of(&[text("ana", t), text("ana", t + MINUTE)]), [First, Last]);
        assert_eq!(places_of(&[text("ana", t), text("ana", t), text("ana", t + MINUTE), text("ana", t + 5 * MINUTE)]), [First, Middle, Middle, Last]);
        assert_eq!([Single, First, Middle, Last].map(Place::ends), [true, false, false, true]);
        assert_eq!([Single, First, Middle, Last].map(Place::begins), [true, true, false, false]);
    }

    #[test]
    fn another_sender_begins_a_new_group() {
        use Place::*;
        let t = noon();
        let list = [text("ana", t), text("ana", t), text("luis", t), text("ana", t), text("ana", t)];
        assert_eq!(places_of(&list), [First, Last, Single, First, Last]);
        // What is one's own is never with what somebody else sent, and is
        // together whatever it says of who sent it.
        let mine = |sender: &str| Message { outgoing: true, ..text(sender, t) };
        assert_eq!(places_of(&[text("ana", t), mine("ana"), mine(""), mine("me")]), [Single, First, Middle, Last]);
    }

    #[test]
    fn a_pause_begins_a_new_group() {
        use Place::*;
        let t = noon();
        assert_eq!(places_of(&[text("ana", t), text("ana", t + 5 * MINUTE - 1)]), [First, Last]);
        assert_eq!(places_of(&[text("ana", t), text("ana", t + 5 * MINUTE)]), [Single, Single]);
        // It counts from one to the next, and not from the first.
        let slow: Vec<Message> = (0..4).map(|n| text("ana", t + n * 4 * MINUTE)).collect();
        assert_eq!(places_of(&slow), [First, Middle, Middle, Last]);
    }

    #[test]
    fn a_new_day_begins_a_new_group() {
        use Place::*;
        let midnight = midnight();
        let list = [text("ana", midnight - MINUTE), text("ana", midnight + MINUTE), text("ana", midnight + 2 * MINUTE)];
        assert_eq!(places_of(&list), [Single, First, Last]);
    }

    #[test]
    fn a_line_between_two_bubbles_separates_them() {
        use Place::*;
        let t = noon();
        let notice = Message { content: Content::Notice { body: "Ana changed the group name".into() }, ..text("ana", t) };
        let list = [text("ana", t), text("ana", t), notice.clone(), text("ana", t), text("ana", t)];
        assert_eq!(places_of(&list), [First, Last, Single, First, Last]);
        assert_eq!(places_of(&[notice.clone(), notice]), [Single, Single]);
    }

    #[test]
    fn the_first_new_message_begins_a_group() {
        use Place::*;
        let t = noon();
        let list: Vec<Message> = (0..4).map(|n| text("ana", t + n)).collect();
        assert_eq!(places_with(&list, Some(2)), [First, Last, First, Last]);
        assert_eq!(places_with(&list, Some(1)), [Single, First, Middle, Last]);
        assert_eq!(places_with(&list, Some(3)), [First, Middle, Last, Single]);
        // Over the first of all there is nothing to part.
        assert_eq!(places_with(&list, Some(0)), places_of(&list));
        // In an album it stands over all of it, whichever picture is new.
        let list = [text("ana", t), part("ana", t, "a"), part("ana", t, "a"), text("ana", t)];
        assert_eq!(places_with(&list, Some(1)), [Single, First, Last]);
        assert_eq!(places_with(&list, Some(2)), [Single, First, Last]);
    }

    #[test]
    fn an_album_is_one_bubble_of_its_group() {
        use Place::*;
        let t = noon();
        let list = [text("ana", t), part("ana", t, "a"), part("ana", t + MINUTE, "a"), text("ana", t + 5 * MINUTE)];
        // From its last picture to the next message there is less than from
        // its first one.
        assert_eq!(places_of(&list), [First, Middle, Last]);
        let list = [part("ana", t, "a"), part("ana", t, "a"), part("luis", t, "b"), part("luis", t, "b")];
        assert_eq!(places_of(&list), [Single, Single]);
    }

    #[test]
    fn a_sender_keeps_the_same_colour_and_all_colours_are_used() {
        assert_eq!(class_of("ana@demo"), class_of("ana@demo"));
        let numbers = |of: fn(u32) -> String| {
            let mut count = [0; COLORS];
            (0..800u32).for_each(|n| count[color_of(&of(n))] += 1);
            count
        };
        // The ways in which networks call people.
        let ways: [fn(u32) -> String; 3] = [|n| (5_000_000 + n).to_string(), |n| format!("1555{:07}@s.whatsapp.net", n * 37), |n| format!("@user{n}:example.org")];
        for way in ways {
            let count = numbers(way);
            assert!(count.iter().all(|n| *n > 50), "{count:?}");
        }
        // The same in every version and in both interfaces.
        assert_eq!(["", "a", "mum", "carlos"].map(color_of), [5, 5, 3, 0]);
    }
}
