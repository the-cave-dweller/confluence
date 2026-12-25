//! Where the messages of a conversation go in its list, and which page of its
//! history is asked for next. Nothing here knows of widgets.

use confluence_core::model::{Content, Message, Timestamp};

/// Messages fetched from the store per page.
pub const PAGE: u32 = 40;
/// Older pages looked through for a message to go to.
pub const HUNT_PAGES: u32 = 20;
/// Pages of the network in a row that may bring nothing to an empty list before
/// it is left at that. A chat that was cleared on this device has a history that
/// is not shown again, however much of it comes.
pub const FRUITLESS: u32 = 2;

/// What the store orders messages by: their time, and among those of one time
/// the number their network gave them. Of equal ones, the first to arrive is
/// the first.
pub type Place = (Timestamp, i64);

pub fn place_of(m: &Message) -> Place {
    (m.ts, m.order)
}

/// How a message got here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way<'a> {
    /// The daemon reported it just now.
    Reported,
    /// With a page of the store, after this one, or as the first of it.
    Paged(Option<&'a str>),
}

/// What becomes of the row of a message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Put {
    /// It has one already, which stays where it is.
    Stays(usize),
    /// Its row is taken out at `from` and put back at `to`, counted without
    /// it.
    Moves { from: usize, to: usize },
    New(usize),
}

/// Where a message goes among the `rows`, given by id and place. One that is
/// loaded keeps its row, and so does one that takes the place of a pending one,
/// `replaces`; the row moves when its time is another by now.
pub fn put(rows: &[(&str, Place)], id: &str, place: Place, replaces: Option<&str>, way: Way) -> Put {
    let row_of = |id: &str| rows.iter().position(|row| row.0 == id);
    let from = row_of(id).or_else(|| replaces.and_then(row_of));
    if let Some(from) = from.filter(|from| rows[*from].1 == place) {
        return Put::Stays(from);
    }
    let rest: Vec<&(&str, Place)> = rows.iter().enumerate().filter(|(at, _)| Some(*at) != from).map(|(_, row)| row).collect();
    let first = rest.partition_point(|row| row.1 < place);
    let last = rest.partition_point(|row| row.1 <= place);
    let to = match way {
        // After every one that is not newer: equal ones keep the order they
        // arrived in.
        Way::Reported => last,
        // A page comes in the order of the store, which places alone do not
        // give: a message follows the one before it in the page, and the first
        // one goes before the loaded ones of its own place.
        Way::Paged(after) => {
            let after = after.and_then(|after| rest.iter().position(|row| row.0 == after));
            after.map_or(first, |after| (after + 1).clamp(first, last))
        }
    };
    match from {
        Some(from) if from == to => Put::Stays(from),
        Some(from) => Put::Moves { from, to },
        None => Put::New(to),
    }
}

/// What to ask the store for to go on before `oldest`, the time of the oldest
/// message that is loaded. Several messages can share that time (an album, a
/// burst within one second) and only some of them may be loaded, so the page
/// starts at that time again and is made longer by the `loaded` ones that come
/// back with it.
pub fn older_page(oldest: Option<Timestamp>, loaded: usize) -> (Option<Timestamp>, u32) {
    match oldest {
        Some(ts) => (Some(ts.saturating_add(1)), PAGE.saturating_add(loaded as u32)),
        None => (None, PAGE),
    }
}

/// Whether a message the daemon reports lies before the loaded window while
/// the store still has pages to give. It is left for the page that reaches it:
/// shown at once it would become the oldest message and paging would go on from
/// it, jumping over everything in between.
pub fn before_window(store_more: bool, oldest: Option<Timestamp>, ts: Timestamp) -> bool {
    store_more && oldest.is_some_and(|oldest| ts <= oldest)
}

/// Whether a message is one of those that count as new until they are read.
/// What is told of the chat itself is not counted everywhere: a strip that is
/// too high up hides nothing.
pub fn is_received(m: &Message) -> bool {
    !m.outgoing && !matches!(m.content, Content::Notice { .. })
}

/// Where the first message goes that was not read yet, among those that are
/// loaded: `received` tells of each whether somebody else wrote it, and
/// `unread` how many of those are new. Gives how many of them lie further back
/// as well, and then the place is that of the first one received.
pub fn unread_place(received: &[bool], unread: u32) -> Option<(usize, u32)> {
    let theirs = received.iter().enumerate().rev().filter(|(_, theirs)| **theirs).map(|(at, _)| at);
    let new: Vec<usize> = theirs.take(unread as usize).collect();
    new.last().map(|first| (*first, unread - new.len() as u32))
}

/// Who gives the next page of older messages.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Store,
    /// It puts the page in the store, from where it is read then.
    Network,
}

pub fn next_page(store_more: bool, net_more: bool) -> Option<Source> {
    if store_more {
        Some(Source::Store)
    } else {
        net_more.then_some(Source::Network)
    }
}

/// Whether a list without anything in it goes on by itself to what is older:
/// nobody can scroll it to ask for that. `fruitless` counts the pages of the
/// network that brought nothing.
pub fn goes_on(next: Option<Source>, fruitless: u32) -> bool {
    match next {
        Some(Source::Store) => true,
        Some(Source::Network) => fruitless < FRUITLESS,
        None => false,
    }
}

/// A message to go to, and how much is still looked through for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hunt {
    pub id: String,
    left: u32,
    /// The last page came from the network and was not read yet.
    fetched: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// It is loaded.
    Show,
    /// An older page is needed.
    Ask(Source),
    GiveUp,
}

impl Hunt {
    pub fn new(id: &str) -> Hunt {
        Hunt { id: id.to_string(), left: HUNT_PAGES, fetched: false }
    }

    /// What to do now that a page came, or at the start. `here` is whether the
    /// message is loaded, `next` who has more.
    pub fn step(&mut self, here: bool, next: Option<Source>) -> Step {
        if here {
            return Step::Show;
        }
        let Some(next) = next else { return Step::GiveUp };
        // A page of the network is counted as it is asked for, not again as it
        // is read.
        let counted = self.fetched && next == Source::Store;
        self.fetched = next == Source::Network;
        if !counted {
            if self.left == 0 {
                return Step::GiveUp;
            }
            self.left -= 1;
        }
        Step::Ask(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_unread_message_is_counted_from_the_end() {
        // Two that are read, two that are not with one of my own in between.
        let received = [true, false, true, true, false, true];
        assert_eq!(unread_place(&received, 1), Some((5, 0)));
        assert_eq!(unread_place(&received, 2), Some((3, 0)));
        assert_eq!(unread_place(&received, 4), Some((0, 0)));
        // More than are loaded: the rest is further back.
        assert_eq!(unread_place(&received, 9), Some((0, 5)));
        assert_eq!(unread_place(&received[1..], 9), Some((1, 6)));
        // Going on before the place that was found, with an older page.
        assert_eq!(unread_place(&[true, true, true], 2), Some((1, 0)));
        assert_eq!(unread_place(&received, 0), None);
        assert_eq!((unread_place(&[], 3), unread_place(&[false, false], 3)), (None, None));
    }

    #[test]
    fn an_empty_list_does_not_ask_without_end() {
        // The network always has more, and none of it is shown.
        let (mut store_more, mut fruitless, mut asked) = (true, 0, Vec::new());
        while let Some(next) = next_page(store_more, true).filter(|next| goes_on(Some(*next), fruitless)) {
            asked.push(next);
            store_more = next == Source::Network;
            fruitless += u32::from(next == Source::Network);
            assert!(asked.len() < 20, "it asks without end");
        }
        use Source::{Network, Store};
        assert_eq!(asked, [Store, Network, Store, Network, Store]);
        // One that was emptied reads what the store still has, and no more.
        assert!(goes_on(Some(Store), FRUITLESS) && !goes_on(Some(Network), FRUITLESS));
        assert!(!goes_on(None, 0));
    }

    /// A message of the store: its id and its time.
    type Stored = (String, Timestamp);

    fn stored(n: u32, ts: Timestamp) -> Stored {
        (n.to_string(), ts)
    }

    fn put_among(items: &[Stored], id: &str, place: Place, replaces: Option<&str>, way: Way) -> Put {
        let rows: Vec<(&str, Place)> = items.iter().map(|i| (i.0.as_str(), (i.1, 0))).collect();
        put(&rows, id, place, replaces, way)
    }

    /// What the view does to its list, without the widgets.
    fn take(items: &mut Vec<Stored>, m: &Stored, replaces: Option<&str>, way: Way) {
        match put_among(items, &m.0, (m.1, 0), replaces, way) {
            Put::Stays(at) => items[at] = m.clone(),
            Put::Moves { from, to } => {
                items.remove(from);
                items.insert(to, m.clone());
            }
            Put::New(to) => items.insert(to, m.clone()),
        }
    }

    fn merge(items: &mut Vec<Stored>, page: &[Stored]) {
        let mut previous: Option<&str> = None;
        for m in page {
            take(items, m, None, Way::Paged(previous));
            previous = Some(&m.0);
        }
    }

    /// What the daemon's store answers to `GetMessages`: the `limit` newest
    /// messages before `before`, oldest first, and whether there are more.
    fn store_page(store: &[Stored], before: Option<Timestamp>, limit: u32) -> (Vec<Stored>, bool) {
        let older: Vec<Stored> = store.iter().filter(|m| before.is_none_or(|b| m.1 < b)).cloned().collect();
        let from = older.len().saturating_sub(limit as usize);
        (older[from..].to_vec(), from > 0)
    }

    /// Pages the whole store in the way the view does, starting from `items`.
    fn page_all(store: &[Stored], items: &mut Vec<Stored>, mut more: bool) {
        let mut rounds = 0;
        while more {
            let oldest = items.first().map(|i| i.1);
            let loaded = items.iter().filter(|i| Some(i.1) == oldest).count();
            let (before, limit) = older_page(oldest, loaded);
            let (page, rest) = store_page(store, before, limit);
            merge(items, &page);
            more = rest;
            rounds += 1;
            assert!(rounds < 100, "paging does not advance");
        }
    }

    #[test]
    fn changed_time_moves_row() {
        let mut items = vec![("b".to_string(), 10), ("a".to_string(), 20)];
        let ids = |items: &[Stored]| items.iter().map(|i| i.0.clone()).collect::<Vec<_>>();
        take(&mut items, &("b".into(), 30), None, Way::Reported);
        assert_eq!(ids(&items), ["a", "b"]);
        assert_eq!(items[1].1, 30);
        // Back again, and the oldest one is the first, which paging goes on
        // from.
        take(&mut items, &("b".into(), 5), None, Way::Reported);
        assert_eq!(ids(&items), ["b", "a"]);
        assert_eq!(items.first().map(|i| i.1), Some(5));
        // Another time that changes nothing leaves the row alone.
        assert_eq!(put_among(&items, "b", (7, 0), None, Way::Reported), Put::Stays(0));
        // With a page it goes to its place as well.
        merge(&mut items, &[("a".into(), 20), ("b".into(), 30)]);
        assert_eq!(ids(&items), ["a", "b"]);
    }

    #[test]
    fn among_those_of_one_time_the_number_counts() {
        let rows = [("x", (10, 1)), ("y", (10, 5)), ("z", (10, 9))];
        assert_eq!(put(&rows, "n", (10, 7), None, Way::Reported), Put::New(2));
        assert_eq!(put(&rows, "x", (10, 6), None, Way::Reported), Put::Moves { from: 0, to: 1 });
        // Without one the last to arrive is the last.
        let rows = [("x", (10, 0)), ("y", (10, 0))];
        assert_eq!(put(&rows, "n", (10, 0), None, Way::Reported), Put::New(2));
        assert_eq!(put(&rows, "x", (10, 0), None, Way::Reported), Put::Stays(0));
    }

    #[test]
    fn a_sent_message_takes_the_row_of_the_pending_one() {
        let items = vec![stored(1, 10), ("local-7".to_string(), 20)];
        // Under its final id, with the time it had or one of the network.
        assert_eq!(put_among(&items, "9", (20, 0), Some("local-7"), Way::Reported), Put::Stays(1));
        assert_eq!(put_among(&items, "9", (25, 0), Some("local-7"), Way::Reported), Put::Stays(1));
        assert_eq!(put_among(&items, "9", (5, 0), Some("local-7"), Way::Reported), Put::Moves { from: 1, to: 0 });
        // It is told of again, and the pending one is gone by then.
        let items = vec![stored(1, 10), ("9".to_string(), 20)];
        assert_eq!(put_among(&items, "9", (20, 0), Some("local-7"), Way::Reported), Put::Stays(1));
        // The pending one was never shown here.
        let items = vec![stored(1, 10)];
        assert_eq!(put_among(&items, "9", (20, 0), Some("local-7"), Way::Reported), Put::New(1));
    }

    #[test]
    fn a_better_copy_keeps_its_place() {
        // The same message again, as it is by then, also with older ones of
        // its time around it.
        let items = vec![stored(1, 10), stored(2, 20), stored(3, 20), stored(4, 30)];
        for (at, id, ts) in [(0, "1", 10), (1, "2", 20), (2, "3", 20), (3, "4", 30)] {
            assert_eq!(put_among(&items, id, (ts, 0), None, Way::Reported), Put::Stays(at));
            // Under the id of the second copy.
            assert_eq!(put_among(&items, id, (ts, 0), Some("hd"), Way::Reported), Put::Stays(at));
        }
    }

    #[test]
    fn a_sent_message_that_is_there_already_keeps_its_own_row() {
        let items = vec![("local-7".to_string(), 20), ("9".to_string(), 21)];
        assert_eq!(put_among(&items, "9", (21, 0), Some("local-7"), Way::Reported), Put::Stays(1));
    }

    #[test]
    fn paging_keeps_messages_that_share_the_time_of_the_oldest_one() {
        // Sixty messages a second apart, except an album of ten sent within
        // one second that the first page cuts in two.
        let store: Vec<Stored> =
            (0..60).map(|i| stored(i, if (15..25).contains(&i) { 15_000 } else { i as Timestamp * 1000 })).collect();
        let (first, more) = store_page(&store, None, PAGE);
        assert_eq!(first.first(), Some(&stored(20, 15_000)), "the album is split by the first page");
        let mut items = Vec::new();
        merge(&mut items, &first);
        page_all(&store, &mut items, more);
        assert_eq!(items, store);
    }

    #[test]
    fn paging_goes_on_when_one_time_fills_more_than_a_page() {
        let store: Vec<Stored> = (0..150).map(|i| stored(i, if i < 130 { 7000 } else { 8000 + i as Timestamp })).collect();
        let (first, more) = store_page(&store, None, PAGE);
        let mut items = Vec::new();
        merge(&mut items, &first);
        page_all(&store, &mut items, more);
        assert_eq!(items, store);
    }

    #[test]
    fn the_first_page_is_asked_for_without_a_time() {
        assert_eq!(older_page(None, 0), (None, PAGE));
        assert_eq!(older_page(Some(5000), 3), (Some(5001), PAGE + 3));
        assert_eq!(older_page(Some(Timestamp::MAX), 1), (Some(Timestamp::MAX), PAGE + 1));
    }

    #[test]
    fn a_message_before_the_window_waits_for_its_page() {
        // The window reaches back to 5000 and the store has more before it.
        assert!(before_window(true, Some(5000), 1000));
        assert!(before_window(true, Some(5000), 5000));
        assert!(!before_window(true, Some(5000), 5001));
        // With the whole store loaded the message is the network's next one.
        assert!(!before_window(false, Some(5000), 1000));
        // Nothing loaded yet: there is no window to be before of.
        assert!(!before_window(true, None, 1000));
    }

    #[test]
    fn an_old_message_reported_early_does_not_hide_what_lies_between() {
        let store: Vec<Stored> = (0..100).map(|i| stored(i, i as Timestamp * 1000)).collect();
        let (first, more) = store_page(&store, None, PAGE);
        let mut items = Vec::new();
        merge(&mut items, &first);
        // A reaction to message 3 is reported while 60 to 99 are shown: it
        // is not part of the window, so paging goes on from message 60.
        assert!(before_window(more, items.first().map(|i| i.1), store[3].1));
        page_all(&store, &mut items, more);
        assert_eq!(items, store);
    }

    #[test]
    fn a_page_keeps_the_order_of_the_store_among_equal_times() {
        let page = [stored(1, 10), stored(2, 20), stored(3, 20)];
        let whole = [stored(1, 10), stored(2, 20), stored(3, 20), stored(4, 30)];
        // 2 and 3 share a time; only 3 is shown.
        let mut items = vec![stored(3, 20), stored(4, 30)];
        merge(&mut items, &page);
        assert_eq!(items, whole);
        // The other half shown: the new one goes after it.
        let mut items = vec![stored(2, 20), stored(4, 30)];
        merge(&mut items, &page);
        assert_eq!(items, whole);
        // A page that starts among equal times goes before the loaded ones.
        let mut items = vec![stored(3, 20)];
        merge(&mut items, &[stored(2, 20), stored(3, 20)]);
        assert_eq!(items, [stored(2, 20), stored(3, 20)]);
        assert_eq!(put_among(&[], "n", (5, 0), None, Way::Paged(None)), Put::New(0));
    }

    /// Goes after a message that comes with the page `with` of a history that
    /// has `store` pages here and `network` ones more. Returns what was asked
    /// for, and whether it was found.
    fn hunt(store: u32, network: u32, with: Option<u32>) -> (Vec<Source>, bool) {
        let (mut stored, mut network, mut read) = (store, network, 0);
        // What the network said last: that there may be more.
        let mut net_more = true;
        let mut asked = Vec::new();
        let mut hunt = Hunt::new("m");
        loop {
            match hunt.step(with.is_some_and(|page| read >= page), next_page(stored > 0, net_more)) {
                Step::Show => return (asked, true),
                Step::GiveUp => return (asked, false),
                Step::Ask(Source::Store) => {
                    stored -= 1;
                    read += 1;
                    asked.push(Source::Store);
                }
                Step::Ask(Source::Network) => {
                    net_more = network > 1;
                    if network > 0 {
                        network -= 1;
                        stored += 1;
                    }
                    asked.push(Source::Network);
                }
            }
        }
    }

    #[test]
    fn a_message_far_back_is_looked_for_page_by_page() {
        use Source::{Network, Store};
        // Loaded already: nothing is asked for.
        assert_eq!(hunt(3, 3, Some(0)), (vec![], true));
        // First what the store has, then what the network has, which is read
        // from the store as well.
        assert_eq!(hunt(1, 3, Some(1)), (vec![Store], true));
        assert_eq!(hunt(1, 3, Some(3)), (vec![Store, Network, Store, Network, Store], true));
        // As in a chat of which nothing older is stored.
        assert_eq!(hunt(0, 3, Some(2)), (vec![Network, Store, Network, Store], true));
    }

    #[test]
    fn it_gives_up_at_the_end_of_the_history_and_after_twenty_pages() {
        // It never comes, and there is nothing older.
        let (asked, found) = hunt(2, 1, None);
        assert_eq!((asked.len(), found), (4, false));
        // Twenty pages of the store, or of the network, which take two
        // requests each.
        assert_eq!(hunt(20, 0, Some(20)), (vec![Source::Store; 20], true));
        assert_eq!(hunt(30, 0, Some(21)), (vec![Source::Store; 20], false));
        let (asked, found) = hunt(0, 30, Some(20));
        assert_eq!((asked.len(), found), (40, true));
        let (asked, found) = hunt(0, 30, Some(21));
        assert_eq!((asked.iter().filter(|s| **s == Source::Network).count(), found), (20, false));
    }
}
