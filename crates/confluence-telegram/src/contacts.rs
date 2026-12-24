//! The people of the address book, and the chat with somebody who may not be in
//! the list yet.
//!
//! The list is asked for with a word that says which one is here, and the
//! server sends it only when there is another. Nothing of this computer's own
//! address book ever goes up.

use std::cmp::Reverse;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use confluence_core::backend::Refused;
use confluence_core::model::{Contact, Timestamp};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::contacts;

use crate::background::PAUSE;
use crate::invites::{Address, address};
use crate::link::{Link, Pauses};
use crate::peers::{self, Kind, Peer, Status, flag};
use crate::shared::{Shared, check, now_ms};
use crate::{errors, media, words};

/// Row of the store's `state`: which list is here.
const LIST: &str = "contacts_hash";
/// Same: that it was asked when each of them was last there.
const SEEN: &str = "contacts_seen";
/// How long the owner of a public name is remembered.
const NAME_KEPT: Duration = Duration::from_secs(24 * 3600);
/// From how many letters on the server is asked. Our own choice.
const ENOUGH: usize = 3;
const FOUND: i32 = 20;

/// Somebody as the lists of people show them.
pub fn contact(shared: &Shared, peer: &Peer) -> Contact {
    let paid = peer.is(flag::NEEDS_PREMIUM) && !peer.is(flag::MUTUAL) && !shared.is_premium();
    Contact {
        account: shared.account.clone(),
        id: peer.id.to_string(),
        name: shared.chat_name(peer),
        detail: address_of(peer),
        avatar: media::avatar(shared, peer),
        chat: shared.knows_chat(peer.id).then(|| peer.id.to_string()),
        frequent: false,
        needs: paid.then(|| "plan".into()),
    }
}

/// How the user would recognise somebody: by name, or else by number.
pub fn address_of(peer: &Peer) -> Option<String> {
    peer.username.as_ref().map(|name| format!("@{name}")).or_else(|| peer.phone.clone())
}

// The list

/// The server's way to say in one number which list it is about.
fn hash(saved: i32, people: &[i64]) -> i64 {
    let mut people: Vec<u64> = people.iter().map(|id| *id as u64).collect();
    people.sort_unstable();
    let all = std::iter::once(saved as u64).chain(people);
    all.fold(0u64, |mut hash, number| {
        hash ^= hash >> 21;
        hash ^= hash << 35;
        hash ^= hash >> 4;
        hash.wrapping_add(number)
    }) as i64
}

fn list_request(shared: &Shared) -> Result<contacts::GetContacts> {
    Ok(contacts::GetContacts { hash: shared.store.number(LIST)?.unwrap_or(0) })
}

/// Takes in the list, unless the one that is here still holds.
fn take(shared: &Shared, answer: &tl::enums::contacts::Contacts) -> Result<()> {
    let tl::enums::contacts::Contacts::Contacts(list) = answer else { return Ok(()) };
    shared.learn(&list.users, &[]);
    let people: Vec<i64> = list.contacts.iter().map(|tl::enums::Contact::Contact(c)| c.user_id).collect();
    for gone in shared.store.set_contacts(&people)? {
        shared.update_known_chat(gone, |_| {});
    }
    shared.store.set_number(LIST, hash(list.saved_count, &people))
}

/// Takes in when each of them was last there.
fn take_seen(shared: &Shared, answer: &[tl::enums::ContactStatus]) -> Result<()> {
    for tl::enums::ContactStatus::Status(s) in answer {
        crate::focus::seen(shared, s.user_id, Status::of(&s.status));
    }
    shared.store.set_number(SEEN, 1)
}

/// The list is another one: it is asked for whole the next time. Until then
/// the one that is here still serves.
pub fn reset(shared: &Shared) {
    if check("reading which contacts are here", shared.store.number(LIST)).is_some() {
        check("saving which contacts are here", shared.store.set_number(LIST, 0));
    }
}

/// `known`: a list is here already. Whoever looks for somebody is better off
/// with that one than waiting for the server's pauses to end.
async fn refresh(shared: &Shared, link: &Link, known: bool) -> Result<()> {
    let pauses = if known { Pauses::Told } else { Pauses::SatOut };
    take(shared, &link.ask(&list_request(shared)?, pauses).await.map_err(errors::refused)?)?;
    if shared.store.number(SEEN)?.is_none() {
        // The list is good without it, and it is asked for again with the next.
        match link.call_now(&contacts::GetStatuses {}).await {
            Ok(answer) => take_seen(shared, &answer)?,
            Err(e) => log::info!("[telegram] nobody says when the contacts were last there: {e}"),
        }
    }
    Ok(())
}

/// Text to compare by: small letters without their accents.
pub fn fold(text: &str) -> String {
    let plain = |c: char| match c {
        // Accents that stand for themselves.
        '\u{300}'..='\u{36f}' => None,
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ǎ' => Some('a'),
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => Some('c'),
        'ď' | 'đ' | 'ð' => Some('d'),
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => Some('e'),
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => Some('g'),
        'ĥ' | 'ħ' => Some('h'),
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' => Some('i'),
        'ĵ' => Some('j'),
        'ķ' => Some('k'),
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => Some('l'),
        'ñ' | 'ń' | 'ņ' | 'ň' => Some('n'),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ǒ' => Some('o'),
        'ŕ' | 'ŗ' | 'ř' => Some('r'),
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => Some('s'),
        'ţ' | 'ť' | 'ŧ' | 'ț' => Some('t'),
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ǔ' => Some('u'),
        'ŵ' => Some('w'),
        'ý' | 'ÿ' | 'ŷ' => Some('y'),
        'ź' | 'ż' | 'ž' => Some('z'),
        'ё' => Some('е'),
        c => Some(c),
    };
    text.chars().flat_map(char::to_lowercase).filter_map(plain).collect()
}

/// The number in what looks like one, with its `+`.
fn number(text: &str) -> Option<String> {
    let written = text.strip_prefix('+')?.chars();
    let digits: String = written.filter(|c| !matches!(c, ' ' | '-' | '(' | ')' | '.')).collect();
    (digits.len() >= 5 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| format!("+{digits}"))
}

fn matches(peer: &Peer, query: &str) -> bool {
    let asked = fold(query.strip_prefix('@').unwrap_or(query));
    let named = !query.starts_with('@') && fold(&peer.name).contains(&asked);
    let digits: String = query.chars().filter(char::is_ascii_digit).collect();
    let numbered = digits.len() >= ENOUGH && peer.phone.as_ref().is_some_and(|p| p.contains(&digits));
    named || numbered || peer.username.as_ref().is_some_and(|name| name.to_lowercase().contains(&asked))
}

/// Whether this is the public name of the peer.
fn is_called(peer: &Peer, name: &str) -> bool {
    let same = |own: &String| own.eq_ignore_ascii_case(name);
    peer.username.as_ref().is_some_and(same) || peer.names.iter().any(|own| own.active && same(&own.name))
}

/// Those who are there first, then by when they were, then by name.
fn sort(people: &mut [Peer], now: Timestamp) {
    let now = now / 1000;
    const DAY: i64 = 24 * 3600;
    let seen = |peer: &Peer| match peer.status {
        Some(status) if status.is_online(now) => i64::MAX,
        Some(Status::Online { until: at } | Status::Offline { since: at }) => at.into(),
        // No more is told than about when.
        Some(Status::Recently { .. }) => now - 3 * DAY,
        Some(Status::Week { .. }) => now - 7 * DAY,
        Some(Status::Month { .. }) => now - 30 * DAY,
        Some(Status::LongAgo) | None => 0,
    };
    people.sort_by_cached_key(|peer| (Reverse(seen(peer)), fold(&peer.name), peer.id));
}

/// The contacts that are here, all or those a query is about.
fn stored(shared: &Shared, query: Option<&str>, now: Timestamp) -> Result<Vec<Peer>> {
    let mut people = shared.store.contacts()?;
    people.retain(|p| p.id != shared.me() && query.is_none_or(|q| matches(p, q)));
    sort(&mut people, now);
    Ok(people)
}

fn search_request(query: &str) -> Option<contacts::Search> {
    let q = query.strip_prefix('@').unwrap_or(query);
    let enough = if query.starts_with('@') { 1 } else { ENOUGH };
    let asked = contacts::Search { broadcasts: false, bots: false, q: q.to_string(), limit: FOUND };
    (q.chars().count() >= enough && !q.starts_with('+')).then_some(asked)
}

/// Whom the server found, without groups and channels.
fn take_found(shared: &Shared, answer: &tl::enums::contacts::Found) -> Vec<Peer> {
    let tl::enums::contacts::Found::Found(found) = answer;
    shared.learn(&found.users, &found.chats);
    let all = found.my_results.iter().chain(&found.results).map(peers::of);
    all.filter_map(|id| shared.peer(id)).filter(|p| p.kind == Kind::User && !p.is(flag::DELETED)).collect()
}

/// Puts together what is here and what was found. A public name that somebody
/// has stands for that person alone.
fn choose(shared: &Shared, query: &str, mut here: Vec<Peer>, found: Vec<Peer>) -> Vec<Contact> {
    for peer in found {
        if peer.id != shared.me() && here.iter().all(|p| p.id != peer.id) {
            here.push(peer);
        }
    }
    if let Some(name) = query.strip_prefix('@')
        && let Some(exact) = here.iter().find(|p| is_called(p, name))
    {
        return vec![contact(shared, exact)];
    }
    here.iter().map(|p| contact(shared, p)).collect()
}

/// The people of the address book; with a query, those it is about and whoever
/// else has a name like it.
pub async fn list(shared: &Shared, query: Option<&str>) -> Result<Vec<Contact>> {
    let query = query.map(str::trim).filter(|q| !q.is_empty());
    let known = shared.store.number(LIST)?.is_some();
    // Somebody who types wants no list each time.
    if query.is_none() || !known {
        let done = match shared.online() {
            Ok(link) => refresh(shared, &link, known).await,
            Err(e) => Err(e),
        };
        match done {
            Err(e) if known => log::info!("[telegram] the contacts are those of before: {e:#}"),
            done => done?,
        }
    }
    let here = stored(shared, query, now_ms())?;
    let Some(query) = query else { return Ok(here.iter().map(|p| contact(shared, p)).collect()) };
    let mut found = Vec::new();
    if let Some(request) = search_request(query)
        && let Ok(link) = shared.online()
    {
        match link.call_now(&request).await {
            Ok(answer) => found = take_found(shared, &answer),
            Err(e) => log::info!("[telegram] looking for people: {e}"),
        }
    }
    Ok(choose(shared, query, here, found))
}

// Whose name or number it is

fn since(now: Timestamp) -> Timestamp {
    now - NAME_KEPT.as_millis() as Timestamp
}

/// Whoever has this public name, if nobody has to be asked.
fn known_name(shared: &Shared, name: &str, now: Timestamp) -> Result<Option<i64>> {
    if let Some(id) = shared.store.resolved(name, since(now))? {
        return Ok(Some(id));
    }
    // Of these a change of name is told.
    let near = |id: &i64| shared.knows_chat(*id) || shared.peer(*id).is_some_and(|p| p.is(flag::CONTACT));
    Ok(shared.store.with_username(name)?.into_iter().find(near))
}

/// Notes what the server says a name or number belongs to.
fn resolved(shared: &Shared, name: Option<&str>, answer: &tl::enums::contacts::ResolvedPeer) -> Result<i64> {
    let tl::enums::contacts::ResolvedPeer::Peer(found) = answer;
    shared.learn(&found.users, &found.chats);
    let id = peers::of(&found.peer);
    if let Some(name) = name {
        let now = now_ms();
        shared.store.set_resolved(name, id, now, since(now))?;
    }
    Ok(id)
}

/// Nobody has the name, which is no fault of the server's.
fn unknown_name(name: &str, e: InvocationError) -> anyhow::Error {
    if e.is("USERNAME_NOT_OCCUPIED") || e.is("USERNAME_INVALID") {
        return Refused(words::fill(words::NOT_A_CHAT, format!("@{name}"))).into();
    }
    errors::refused(e)
}

/// Whoever has this public name. The server limits these questions hard: it is
/// asked once a day, and never while the user types.
pub async fn by_name(shared: &Shared, name: &str) -> Result<i64> {
    if let Some(id) = known_name(shared, name, now_ms())? {
        return Ok(id);
    }
    let _turn = shared.careful.lock().await;
    if let Some(id) = known_name(shared, name, now_ms())? {
        return Ok(id);
    }
    let link = shared.online()?;
    let answer = link.call(&contacts::ResolveUsername { username: name.to_string(), referer: None }).await;
    tokio::time::sleep(PAUSE).await;
    resolved(shared, Some(name), &answer.map_err(|e| unknown_name(name, e))?)
}

async fn by_number(shared: &Shared, number: &str) -> Result<i64> {
    if let Some(id) = shared.store.with_phone(number)? {
        return Ok(id);
    }
    let _turn = shared.careful.lock().await;
    let link = shared.online()?;
    let phone = number.trim_start_matches('+').to_string();
    let answer = link.call(&contacts::ResolvePhone { phone }).await;
    tokio::time::sleep(PAUSE).await;
    resolved(shared, None, &answer.map_err(errors::refused)?)
}

/// Shows the chat with somebody, or a group or channel to look at, without
/// writing there.
fn open(shared: &Shared, id: i64) -> Result<String> {
    shared.input(id).context(Refused(words::CHAT_UNKNOWN.into()))?;
    shared.update_chat(id, |_| {});
    Ok(id.to_string())
}

/// The chat with whoever the user names: a contact, a public name, a link to
/// one or a phone number.
pub async fn start(shared: &Arc<Shared>, whom: &str) -> Result<String> {
    let whom = whom.trim();
    let id = match (number(whom), address(whom)) {
        (Some(number), _) => by_number(shared, &number).await?,
        (_, Some(Address::Number(number))) => by_number(shared, &number).await?,
        (_, Some(Address::Name(name))) => by_name(shared, &name).await?,
        (_, Some(Address::Chat(chat))) => chat.whole()?,
        (_, Some(Address::Invite(_)) | None) => return Err(Refused(words::fill(words::NOT_A_CHAT, whom)).into()),
    };
    open(shared, id)
}

#[cfg(test)]
mod tests {
    use confluence_core::backend::Host;
    use confluence_core::model::Membership;

    use tl::Serializable;

    use super::*;
    use crate::link::tests::{is_a, rpc, scripted};
    use crate::peers::channel;
    use crate::tests::{ANA, Bench, ME, bench, supergroup, user};

    const NOW: Timestamp = 1_700_000_000_000;

    fn person(id: i64, name: &str, status: Option<tl::enums::UserStatus>) -> tl::enums::User {
        let mut u = user(id, name);
        (u.contact, u.status) = (true, status);
        u.into()
    }

    fn book(b: &Bench, people: Vec<tl::enums::User>) {
        let contacts = people.iter().map(|u| tl::types::Contact { user_id: u.id(), mutual: false }.into()).collect();
        take(&b.shared, &tl::types::contacts::Contacts { contacts, saved_count: 0, users: people }.into()).unwrap();
    }

    fn names(people: &[Peer]) -> Vec<&str> {
        people.iter().map(|p| p.name.as_str()).collect()
    }

    fn was(at: i64) -> Option<tl::enums::UserStatus> {
        Some(tl::types::UserStatusOffline { was_online: at as i32 }.into())
    }

    fn found(users: Vec<tl::enums::User>, chats: Vec<tl::enums::Chat>) -> tl::enums::contacts::Found {
        let id = |c: &tl::enums::Chat| peers::from_chat(c).unwrap().id;
        let all = users.iter().map(|u| u.id()).chain(chats.iter().map(id));
        let results = all.map(peers::testing::peer).collect();
        tl::types::contacts::Found { my_results: Vec::new(), results, chats, users }.into()
    }

    #[tokio::test]
    async fn online_people_come_first() {
        let b = bench("contacts-order");
        let now = NOW / 1000;
        let online = Some(tl::types::UserStatusOnline { expires: now as i32 + 60 }.into());
        let recently = Some(tl::types::UserStatusRecently { by_me: false }.into());
        book(&b, vec![
            person(20, "Zoe", None),
            person(21, "Bea", None),
            person(22, "Carl", recently),
            person(23, "Dora", was(now - 60)),
            person(24, "Eva", online),
            person(25, "Fran", was(now - 30)),
            person(26, "Gil", was(now - 10 * 24 * 3600)),
        ]);
        let people = stored(&b.shared, None, NOW).unwrap();
        assert_eq!(names(&people), ["Eva", "Fran", "Dora", "Carl", "Gil", "Bea", "Zoe"]);
        // What the server says apart of when they were there counts as well.
        let status = tl::types::ContactStatus { user_id: 20, status: was(now - 5).unwrap() };
        take_seen(&b.shared, &[status.into()]).unwrap();
        assert_eq!(names(&stored(&b.shared, None, NOW).unwrap())[..2], ["Eva", "Zoe"]);
        assert_eq!(b.shared.store.number(SEEN).unwrap(), Some(1));
    }

    #[tokio::test]
    async fn a_name_without_accents_matches() {
        let b = bench("contacts-query");
        let mut ines = user(20, "Inés");
        (ines.last_name, ines.username) = (Some("Muñoz".into()), Some("ines_m".into()));
        (ines.phone, ines.contact) = (Some("34600111222".into()), true);
        book(&b, vec![ines.into(), person(21, "Bob", None)]);
        let asked = |query: &str| -> Vec<String> {
            let people = stored(&b.shared, Some(query), NOW).unwrap();
            people.iter().map(|p| p.name.clone()).collect()
        };
        for query in ["ines", "MUNOZ", "és mu", "@ines", "+34600", "nés"] {
            assert_eq!(asked(query), ["Inés Muñoz"], "{query}");
        }
        assert!(asked("@munoz").is_empty() && asked("x").is_empty());
        assert_eq!(fold("ÁRBOL Žižek Łódź e\u{301}"), "arbol zizek lodz e");
    }

    #[tokio::test]
    async fn the_list_is_asked_for_by_its_number() {
        let b = bench("contacts-list");
        assert_eq!(list_request(&b.shared).unwrap().hash, 0);
        book(&b, vec![person(20, "Zoe", None), person(21, "Bea", None)]);
        let number = list_request(&b.shared).unwrap().hash;
        assert_eq!(number, hash(0, &[21, 20]));
        // The same one again says nothing.
        take(&b.shared, &tl::enums::contacts::Contacts::NotModified).unwrap();
        assert_eq!(stored(&b.shared, None, NOW).unwrap().len(), 2);
        // Whoever is not in the next one is no contact any more.
        book(&b, vec![person(21, "Bea", None)]);
        assert_eq!(names(&stored(&b.shared, None, NOW).unwrap()), ["Bea"]);
        assert!(!b.shared.peer(20).unwrap().is(flag::CONTACT));
        crate::updates::handle(&b.shared, &tl::enums::Update::ContactsReset);
        assert_eq!(list_request(&b.shared).unwrap().hash, 0);
    }

    #[tokio::test]
    async fn the_list_that_is_here_serves_until_the_next_one() {
        let b = bench("contacts-renewed");
        let changed = || {
            let update = tl::types::UpdateUser { user_id: 20 }.into();
            crate::updates::handle(&b.shared, &update);
        };
        // A list that never came is not an empty one.
        changed();
        assert!(list(&b.shared, None).await.is_err());
        book(&b, vec![person(20, "Zoe", None), person(21, "Bea", None)]);
        changed();
        assert_eq!(list_request(&b.shared).unwrap().hash, 0);
        let names = |people: Vec<Contact>| people.into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(names(list(&b.shared, None).await.unwrap()), ["Bea", "Zoe"]);
        assert_eq!(names(list(&b.shared, Some("zo")).await.unwrap()), ["Zoe"]);
        // Nor does anybody wait half a minute to see it.
        b.shared.set_link(Some(Arc::new(scripted(|_, _| Err(rpc(420, "FLOOD_WAIT_30"))))));
        let soon = std::time::Duration::from_secs(10);
        let people = tokio::time::timeout(soon, list(&b.shared, None)).await.unwrap().unwrap();
        assert_eq!(names(people), ["Bea", "Zoe"]);
        // A new list is good without what is asked for apart.
        let link = Arc::new(scripted(|_, request| {
            if is_a::<contacts::GetStatuses>(request) {
                return Err(rpc(420, "FLOOD_WAIT_30"));
            }
            let contacts = vec![tl::types::Contact { user_id: 22, mutual: false }.into()];
            let users = vec![person(22, "Carl", None)];
            let list = tl::types::contacts::Contacts { contacts, saved_count: 0, users };
            Ok(tl::enums::contacts::Contacts::from(list).to_bytes())
        }));
        b.shared.set_link(Some(link.clone()));
        assert_eq!(names(list(&b.shared, None).await.unwrap()), ["Carl"]);
        assert_eq!(link.asked().len(), 2);
        assert_eq!(b.shared.store.number(SEEN).unwrap(), None);
    }

    #[tokio::test]
    async fn a_typed_name_comes_back_as_one_contact() {
        let b = bench("contacts-typed");
        assert!(search_request("an").is_none() && search_request("+34600111222").is_none());
        assert_eq!(search_request("@an").unwrap().q, "an");
        let named = |id: i64, name: &str| {
            let mut u = user(id, name);
            u.username = Some(name.to_lowercase());
            u.into()
        };
        let trips = tl::types::Channel { username: Some("anat".into()), ..supergroup(8, "Trips") };
        let answer = found(vec![named(20, "Anat"), named(21, "Anatol"), named(ME, "Ana")], vec![trips.into()]);
        let people = take_found(&b.shared, &answer);
        let told = |query: &str| -> Vec<Contact> { choose(&b.shared, query, Vec::new(), people.clone()) };
        assert_eq!(told("@AnAt").iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["20"]);
        assert_eq!(told("@AnAt")[0].detail.as_deref(), Some("@anat"));
        // Without the exact one, whoever comes near, but no groups and not me.
        assert_eq!(told("@ana").iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["20", "21"]);
        assert!(told("@ana")[0].chat.is_none());
        // Nobody was added to the address book by that.
        assert!(b.shared.store.contacts().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_known_name_is_not_resolved_twice() {
        let b = bench("contacts-names");
        assert_eq!(known_name(&b.shared, "trips", NOW).unwrap(), None);
        let trips = tl::types::Channel { username: Some("Trips".into()), left: true, ..supergroup(8, "Trips") };
        let answer = tl::types::contacts::ResolvedPeer {
            peer: peers::testing::peer(channel(8)),
            chats: vec![trips.into()],
            users: Vec::new(),
        };
        assert_eq!(resolved(&b.shared, Some("trips"), &answer.into()).unwrap(), channel(8));
        let now = now_ms();
        assert_eq!(known_name(&b.shared, "TRIPS", now).unwrap(), Some(channel(8)));
        // After a day it may be somebody else's.
        assert_eq!(known_name(&b.shared, "trips", now + 25 * 3600 * 1000).unwrap(), None);
        // It is there to be looked at, and to be joined.
        assert_eq!(start(&b.shared, "@trips").await.unwrap(), channel(8).to_string());
        let chat = b.host.get_chat("", &channel(8).to_string()).unwrap();
        assert_eq!((chat.membership, chat.preview.as_str()), (Membership::Visitor, ""));
        assert_eq!(chat.closed.unwrap().remedy.as_deref(), Some("join"));
        assert_eq!(known_name(&b.shared, "trips", now + 25 * 3600 * 1000).unwrap(), Some(channel(8)));
    }

    #[tokio::test]
    async fn a_hidden_number_has_a_sentence() {
        let b = bench("contacts-number");
        let refused = |e: anyhow::Error| e.downcast_ref::<Refused>().unwrap().0.clone();
        assert_eq!(refused(errors::refused(rpc(400, "PHONE_NOT_OCCUPIED"))), words::NUMBER_UNKNOWN);
        assert_eq!(refused(unknown_name("nobody", rpc(400, "USERNAME_NOT_OCCUPIED"))), "not a Telegram chat: @nobody");
        // One that is in the address book needs no question.
        let mut ana = user(ANA, "Ana");
        ana.phone = Some("34600111222".into());
        b.shared.learn(&[ana.into()], &[]);
        assert_eq!(start(&b.shared, "+34 600 11-12-22").await.unwrap(), ANA.to_string());
        assert_eq!(start(&b.shared, &ANA.to_string()).await.unwrap(), ANA.to_string());
        assert_eq!(refused(start(&b.shared, "t.me/+AbCdEf").await.unwrap_err()), "not a Telegram chat: t.me/+AbCdEf");
        assert_eq!(refused(start(&b.shared, "77").await.unwrap_err()), words::CHAT_UNKNOWN);
    }
}
