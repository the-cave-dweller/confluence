//! Albums: pictures or files that were sent together and share one bubble.
//! Which messages those are, what the bubble says of all of them at once, and
//! where each picture goes in it. Nothing here knows of widgets.

use std::ops::Range;

use confluence_core::model::*;

use crate::bubbles::day_of;

/// Room between two pictures of an album.
pub const GAP: i32 = 2;
/// Pictures that have a place of their own. The last of them says how many
/// more there are.
const CELLS: usize = 6;

/// The album a message is a part of. A sticker stands on its own, and so does
/// what is no file any more.
fn album_of(m: &Message) -> Option<&str> {
    match &m.content {
        Content::Media(media) if media.kind != MediaKind::Sticker => m.album.as_deref().filter(|album| !album.is_empty()),
        _ => None,
    }
}

/// Whether a message goes on with the album of the one right before it. The
/// line that says that a day begins stands between two of them.
fn goes_on(before: &Message, m: &Message) -> bool {
    let same = album_of(before).is_some_and(|album| album_of(m) == Some(album));
    same && (before.outgoing, &before.sender) == (m.outgoing, &m.sender) && day_of(before.ts) == day_of(m.ts)
}

/// Which of the messages of a list, in its order, share a bubble: all of them
/// in runs, most of them of one.
pub fn runs(messages: &[&Message]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for at in 0..messages.len() {
        match out.last_mut() {
            Some(run) if goes_on(messages[at - 1], messages[at]) => run.end = at + 1,
            _ => out.push(at..at + 1),
        }
    }
    out
}

/// The first of the messages that share a bubble with the one at `at`: its row
/// holds the bubble.
pub fn first_of(messages: &[&Message], at: usize) -> usize {
    (1..=at).rev().find(|at| !goes_on(messages[at - 1], messages[*at])).unwrap_or(0)
}

/// The caption of a message, if it has one.
pub fn caption_of(m: &Message) -> Option<&str> {
    match &m.content {
        Content::Media(media) => media.caption.as_deref().filter(|caption| !caption.is_empty()),
        _ => None,
    }
}

/// Where the captions of an album go: those of its files each under its own,
/// when there are several, and beneath all of it the one there is, or the
/// first of its pictures.
pub fn captions<'a>(pictures: &[&'a Message], files: &[&'a Message]) -> (Vec<Option<&'a str>>, Option<&'a str>) {
    let of = |parts: &[&'a Message]| parts.iter().map(|m| caption_of(m)).collect::<Vec<_>>();
    let (above, own) = (of(pictures), of(files));
    let mut all = above.iter().chain(&own).flatten();
    match (all.next(), all.next()) {
        (_, Some(_)) => (own, above.into_iter().flatten().next()),
        (one, None) => (vec![None; files.len()], one.copied()),
    }
}

/// The part of an album that a tap on one of its reactions is about: the one
/// the user gave it to, or else one that has it.
pub fn reacted<'a>(parts: &[&'a Message], emoji: &str) -> Option<&'a Message> {
    let has = |mine: bool| parts.iter().find(|m| m.reactions.iter().any(|r| r.emoji == emoji && (r.mine || !mine)));
    has(true).or_else(|| has(false)).copied()
}

/// How far the parts of an album got: as far as the one that got least.
pub fn worst(parts: &[&Message]) -> Delivery {
    let rank = |status: Delivery| match status {
        Delivery::Failed => 0,
        Delivery::Pending => 1,
        Delivery::Sent => 2,
        Delivery::Delivered => 3,
        Delivery::Read => 4,
    };
    parts.iter().map(|m| m.status).min_by_key(|status| rank(*status)).unwrap_or_default()
}

/// The reactions to all the parts, each once.
fn reactions(parts: &[&Message]) -> Vec<Reaction> {
    let mut out: Vec<Reaction> = Vec::new();
    for r in parts.iter().flat_map(|m| &m.reactions) {
        match out.iter_mut().find(|known| known.emoji == r.emoji) {
            Some(known) => {
                known.count += r.count;
                known.mine |= r.mine;
            }
            None => out.push(r.clone()),
        }
    }
    out
}

/// An album as the one message that its bubble tells of: the first of its
/// parts, with the first caption, the time of the last one and what became of
/// all of them.
pub fn together(parts: &[&Message]) -> Message {
    let (Some(first), Some(last)) = (parts.first(), parts.last()) else { return Message::default() };
    let mut whole = Message::clone(first);
    if let Content::Media(media) = &mut whole.content {
        media.caption = parts.iter().find_map(|m| caption_of(m)).map(str::to_string);
    }
    whole.ts = last.ts;
    whole.status = worst(parts);
    whole.edited = parts.iter().any(|m| m.edited);
    whole.reactions = reactions(parts);
    if let Some(answer) = parts.iter().find(|m| m.reply_to.is_some()) {
        (whole.reply_to, whole.reply) = (answer.reply_to.clone(), answer.reply.clone());
    }
    let waits = |m: &&&Message| m.send.as_ref().is_some_and(|send| send.phase == SendPhase::Waiting);
    whole.send = parts.iter().find(waits).and_then(|m| m.send.clone());
    whole
}

/// The place of a picture in its album.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// How many pictures come after this one and have no place.
    pub more: Option<u32>,
}

/// The places of the pictures of an album of `n` in a bubble with room for
/// `width`, which they fill. Beyond `own` they get wider, but not higher.
pub fn layout(n: usize, width: i32, own: i32) -> Vec<Cell> {
    let base = width.min(own);
    let mut cells = Vec::new();
    let mut row = |of: i32, y: i32| {
        let side = (base - GAP * (of - 1)) / of;
        // The pixels that are left over go one to each.
        let start = |i: i32| i * (width + GAP) / of;
        cells.extend((0..of).map(|i| Cell { x: start(i), y, w: start(i + 1) - GAP - start(i), h: side, more: None }));
        y + side + GAP
    };
    match n {
        0 => {}
        1 | 2 => {
            row(n as i32, 0);
        }
        3 => {
            // One large, and two beside it that are as high together.
            let side = (base - 2 * GAP) / 3;
            let x = width - side;
            cells.push(Cell { x: 0, y: 0, w: x - GAP, h: 2 * side + GAP, more: None });
            cells.extend([0, side + GAP].map(|y| Cell { x, y, w: side, h: side, more: None }));
        }
        _ => {
            let (above, below) = match n {
                4 => (2, 2),
                5 => (2, 3),
                _ => (3, 3),
            };
            let next = row(above, 0);
            row(below, next);
        }
    }
    if n > CELLS
        && let Some(last) = cells.last_mut()
    {
        last.more = Some((n - CELLS) as u32);
    }
    cells
}

/// How high all of that is.
pub fn height(cells: &[Cell]) -> i32 {
    cells.iter().map(|cell| cell.y + cell.h).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(id: &str, sender: &str, ts: Timestamp) -> Message {
        Message {
            id: id.into(),
            sender: sender.into(),
            ts,
            content: Content::Text { body: "x".into() },
            ..Default::default()
        }
    }

    fn part(id: &str, sender: &str, ts: Timestamp, album: &str) -> Message {
        let content = Content::Media(Media { kind: MediaKind::Image, ..Default::default() });
        Message { album: Some(album.into()), content, ..text(id, sender, ts) }
    }

    /// The runs of these messages, as the ids in them.
    fn ids(messages: &[Message]) -> Vec<String> {
        let all: Vec<&Message> = messages.iter().collect();
        let of = |run: &Range<usize>| all[run.clone()].iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(" ");
        runs(&all).iter().map(of).collect()
    }

    #[test]
    fn neighbours_of_one_album_share_a_bubble() {
        assert!(ids(&[]).is_empty());
        let list = [
            text("t", "ana", 1),
            part("a1", "ana", 2, "a"),
            part("a2", "ana", 3, "a"),
            part("b1", "ana", 4, "b"),
            part("b2", "ana", 5, "b"),
            part("b3", "ana", 6, "b"),
            text("u", "ana", 7),
        ];
        assert_eq!(ids(&list), ["t", "a1 a2", "b1 b2 b3", "u"]);
        // One alone is a message like any other.
        assert_eq!(ids(&list[2..4]), ["a2", "b1"]);
    }

    #[test]
    fn a_message_between_two_parts_separates_them() {
        let list = [part("a1", "ana", 1, "a"), part("a2", "ana", 2, "a"), text("x", "leo", 3), part("a3", "ana", 4, "a")];
        assert_eq!(ids(&list), ["a1 a2", "x", "a3"]);
        // Another one may give its album the same name.
        let list = [part("a1", "ana", 1, "a"), part("x1", "leo", 2, "a"), part("x2", "leo", 3, "a")];
        assert_eq!(ids(&list), ["a1", "x1 x2"]);
        let mine = Message { outgoing: true, ..part("a2", "ana", 2, "a") };
        assert_eq!(ids(&[part("a1", "ana", 1, "a"), mine]), ["a1", "a2"]);
    }

    #[test]
    fn what_is_no_file_is_no_part() {
        let deleted = Message { content: Content::Deleted, ..part("a2", "ana", 2, "a") };
        assert_eq!(ids(&[part("a1", "ana", 1, "a"), deleted, part("a3", "ana", 3, "a")]), ["a1", "a2", "a3"]);
        let sticker = |id: &str| {
            let content = Content::Media(Media { kind: MediaKind::Sticker, ..Default::default() });
            Message { content, ..part(id, "ana", 2, "a") }
        };
        assert_eq!(ids(&[sticker("s1"), sticker("s2")]), ["s1", "s2"]);
        // An album without a name is none.
        assert_eq!(ids(&[part("a1", "ana", 1, ""), part("a2", "ana", 1, "")]), ["a1", "a2"]);
    }

    #[test]
    fn a_new_day_begins_a_new_bubble() {
        let day = 24 * 60 * 60 * 1000;
        assert_eq!(ids(&[part("a1", "ana", day, "a"), part("a2", "ana", 3 * day, "a")]), ["a1", "a2"]);
    }

    #[test]
    fn an_album_cut_by_the_edge_of_a_page_is_whole_with_the_next_one() {
        let store: Vec<Message> = (0..5).map(|n| part(&format!("a{n}"), "ana", 10, "a")).collect();
        assert_eq!(ids(&store[2..]), ["a2 a3 a4"]);
        assert_eq!(ids(&store), ["a0 a1 a2 a3 a4"]);
    }

    #[test]
    fn a_part_that_arrives_later_joins_in_place() {
        let mut list = vec![part("a1", "ana", 1, "a"), part("a3", "ana", 3, "a"), text("t", "leo", 4)];
        assert_eq!(ids(&list), ["a1 a3", "t"]);
        list.insert(1, part("a2", "ana", 2, "a"));
        assert_eq!(ids(&list), ["a1 a2 a3", "t"]);
        // Before all of them: the bubble goes to its row.
        list.insert(0, part("a0", "ana", 0, "a"));
        assert_eq!(ids(&list), ["a0 a1 a2 a3", "t"]);
        list.remove(1);
        assert_eq!(ids(&list), ["a0 a2 a3", "t"]);
    }

    #[test]
    fn a_part_leads_to_the_row_of_its_album() {
        let list = [
            text("t", "ana", 1),
            part("a1", "ana", 2, "a"),
            part("a2", "ana", 3, "a"),
            part("a3", "ana", 4, "a"),
            part("b1", "ana", 5, "b"),
            text("u", "leo", 6),
        ];
        let all: Vec<&Message> = list.iter().collect();
        let first: Vec<usize> = (0..all.len()).map(|at| first_of(&all, at)).collect();
        assert_eq!(first, [0, 1, 1, 1, 4, 5]);
        for run in runs(&all) {
            assert!(run.clone().all(|at| first_of(&all, at) == run.start));
        }
    }

    #[test]
    fn the_tick_is_that_of_the_part_that_got_least() {
        use Delivery::*;
        let says = |all: &[Delivery]| {
            let parts: Vec<Message> = all.iter().map(|status| Message { status: *status, ..Default::default() }).collect();
            worst(&parts.iter().collect::<Vec<_>>())
        };
        assert_eq!(says(&[Read, Read]), Read);
        assert_eq!(says(&[Read, Delivered, Read]), Delivered);
        assert_eq!(says(&[Sent, Delivered]), Sent);
        assert_eq!(says(&[Read, Pending, Sent]), Pending);
        assert_eq!(says(&[Pending, Sent, Failed, Read]), Failed);
    }

    #[test]
    fn an_album_is_told_of_as_one_message() {
        let with = |id: &str, caption: Option<&str>| {
            let content =
                Content::Media(Media { kind: MediaKind::Image, caption: caption.map(str::to_string), ..Default::default() });
            Message { content, ..part(id, "ana", 1000, "a") }
        };
        let gave = |emoji: &str, count, mine| Reaction { emoji: emoji.into(), count, mine, ..Default::default() };
        let one = Message { reactions: vec![gave("👍", 2, false), gave("😮", 1, false)], ..with("a1", Some("")) };
        let two = Message {
            ts: 2000,
            reply_to: Some("q".into()),
            reactions: vec![gave("❤️", 1, false), gave("👍", 1, true)],
            ..with("a2", Some("The lake"))
        };
        let three = Message { ts: 3000, edited: true, ..with("a3", Some("Later")) };
        let whole = together(&[&one, &two, &three]);
        assert_eq!((whole.id.as_str(), whole.ts, whole.edited), ("a1", 3000, true));
        assert_eq!(caption_of(&whole), Some("The lake"));
        assert_eq!(whole.reply_to.as_deref(), Some("q"));
        assert_eq!(whole.reactions, [gave("👍", 3, true), gave("😮", 1, false), gave("❤️", 1, false)]);
        // What it waits for is that of a part that waits.
        let waits = SendState { phase: SendPhase::Waiting, code: fail::OFFLINE.into(), ..Default::default() };
        let queued = Message { send: Some(waits.clone()), ..two };
        assert_eq!(together(&[&one, &queued, &three]).send, Some(waits));
        assert_eq!(together(&[&one, &three]).send, None);
    }

    #[test]
    fn several_captions_go_each_with_its_file() {
        let of = |kind: MediaKind, caption: &str| {
            let media = Media { kind, caption: Some(caption.into()).filter(|text: &String| !text.is_empty()), ..Default::default() };
            Message { content: Content::Media(media), ..Default::default() }
        };
        let (picture, file) = (|text: &str| of(MediaKind::Image, text), |text: &str| of(MediaKind::File, text));
        let place = |pictures: &[Message], files: &[Message]| {
            let (own, all) = captions(&pictures.iter().collect::<Vec<_>>(), &files.iter().collect::<Vec<_>>());
            (own.into_iter().map(|text| text.unwrap_or_default().to_string()).collect::<Vec<_>>(), all.map(str::to_string))
        };
        // One is that of all of it, wherever it came with.
        assert_eq!(place(&[], &[file(""), file("Both")]), (vec!["".into(), "".into()], Some("Both".into())));
        assert_eq!(place(&[picture("Here")], &[file("")]), (vec!["".into()], Some("Here".into())));
        assert_eq!(place(&[picture("")], &[]), (vec![], None));
        assert_eq!(place(&[], &[file("One"), file(""), file("Two")]), (vec!["One".into(), "".into(), "Two".into()], None));
        assert_eq!(place(&[picture("Here")], &[file("One")]), (vec!["One".into()], Some("Here".into())));
        // Those of the pictures are read where each is seen on its own.
        assert_eq!(place(&[picture("One"), picture("Two")], &[]), (vec![], Some("One".into())));
    }

    #[test]
    fn a_reaction_is_taken_back_from_the_part_that_has_it() {
        let with = |id: &str, reactions: &[(&str, bool)]| {
            let of = |(emoji, mine): &(&str, bool)| Reaction { emoji: emoji.to_string(), count: 1, mine: *mine, ..Default::default() };
            Message { reactions: reactions.iter().map(of).collect(), ..part(id, "ana", 1, "a") }
        };
        let parts = [with("a1", &[]), with("a2", &[("👍", false)]), with("a3", &[("👍", true), ("😮", false)])];
        let parts: Vec<&Message> = parts.iter().collect();
        let of = |emoji: &str| reacted(&parts, emoji).map(|m| m.id.as_str());
        assert_eq!((of("👍"), of("😮"), of("🎉")), (Some("a3"), Some("a3"), None));
        assert_eq!(reacted(&parts[..2], "👍").map(|m| m.id.as_str()), Some("a2"));
    }

    /// Whether two places lie on each other or nearer than the gap.
    fn touch(a: &Cell, b: &Cell) -> bool {
        a.x < b.x + b.w + GAP && b.x < a.x + a.w + GAP && a.y < b.y + b.h + GAP && b.y < a.y + a.h + GAP
    }

    #[test]
    fn the_pictures_of_an_album_fill_it_and_never_overlap() {
        for width in [120, 173, 260, 320, 338, 700] {
            for n in 1..=8 {
                let cells = layout(n, width, 320);
                let tall = height(&cells);
                assert_eq!(cells.len(), n.min(6), "{n} in {width}");
                for (i, cell) in cells.iter().enumerate() {
                    assert!(cell.w > 0 && cell.h > 0 && cell.x >= 0 && cell.y >= 0, "{n} in {width}: {cell:?}");
                    assert!(cells[i + 1..].iter().all(|other| !touch(cell, other)), "{n} in {width}: {cells:?}");
                }
                // Every line of it, from top to bottom, is taken from side to
                // side but for the gaps.
                for y in 0..tall {
                    let across: Vec<&Cell> = cells.iter().filter(|cell| (cell.y..cell.y + cell.h).contains(&y)).collect();
                    if across.is_empty() {
                        continue;
                    }
                    let taken: i32 = across.iter().map(|cell| cell.w).sum();
                    let beside = if n == 3 { 2 } else { across.len() as i32 };
                    // Beside the large one there is the gap between the two.
                    if across.len() as i32 == beside {
                        assert_eq!(taken + GAP * (beside - 1), width, "{n} in {width} at {y}");
                    }
                }
                assert!(cells.iter().any(|cell| cell.x == 0) && cells.iter().any(|cell| cell.x + cell.w == width));
            }
        }
    }

    #[test]
    fn the_form_of_an_album_by_how_many_there_are() {
        let cell = |x, y, w, h| Cell { x, y, w, h, more: None };
        assert_eq!(layout(2, 260, 260), [cell(0, 0, 129, 129), cell(131, 0, 129, 129)]);
        assert_eq!(layout(3, 260, 260), [cell(0, 0, 173, 172), cell(175, 0, 85, 85), cell(175, 87, 85, 85)]);
        let rows = |n| {
            let cells = layout(n, 260, 260);
            let mut tops: Vec<i32> = cells.iter().map(|cell| cell.y).collect();
            tops.dedup();
            tops.iter().map(|top| cells.iter().filter(|cell| cell.y == *top).count()).collect::<Vec<_>>()
        };
        assert_eq!((rows(4), rows(5), rows(6), rows(7), rows(8)), (vec![2, 2], vec![2, 3], vec![3, 3], vec![3, 3], vec![3, 3]));
        assert!(layout(0, 260, 260).is_empty() && height(&[]) == 0);
        // The last place tells of those that have none.
        let more = |n| layout(n, 260, 260).iter().map(|cell| cell.more).collect::<Vec<_>>();
        assert!(more(6).iter().all(Option::is_none));
        assert_eq!(more(7), [None, None, None, None, None, Some(1)]);
        assert_eq!(more(8)[5], Some(2));
        // With more room than their own they grow wider, and not higher.
        assert_eq!(height(&layout(4, 700, 260)), height(&layout(4, 260, 260)));
        assert!(height(&layout(4, 700, 320)) > height(&layout(4, 700, 260)));
    }
}
