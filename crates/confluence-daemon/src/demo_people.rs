//! The people of the demo account: whom one can write to, who is in its
//! groups, what each conversation allows, and what the user did about them.
//! That is remembered as the server of a network would.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Result, anyhow, bail};
use confluence_core::backend::{HostRef, SendFailed};
use confluence_core::model::*;
use serde::{Deserialize, Serialize};

use crate::chats::BAD_REQUEST;
use crate::hub::{NO_CHAT, lock, now_ms};
use crate::rules::NOT_IN_CHAT;

/// Where what the server remembers is kept.
const BOOK: &str = "demo-book";
/// The id of the account's own user, and its name.
pub const ME: (&str, &str) = ("demo@localhost", "Demo");
const MINUTE: i64 = 60_000;
/// Most members in the details of a group.
const LISTED: usize = 200;

/// Whom only an invitation brings into a group, and who is in no more of them.
const INVITED_ONLY: &str = "vera";
const IN_NO_MORE: &str = "petra";
pub const TOO_MANY_GROUPS: &str = "This person is in too many groups and channels";
pub const ONLY_ADMINS: &str = "Only an administrator can do that";
/// What a chat that takes no messages answers.
pub const NOT_THERE: &str = "You are no longer in this chat";
pub const BLOCKED: &str = "You blocked this contact";
pub const NOT_HERE: &str = "You cannot send messages here";
/// What the network can say when it does not take a message.
pub const FAILURES: [&str; 22] = crate::outbox::CODES;
/// So many of the messages that did not go the first time are remembered.
const WAITED: usize = 20;
/// What is asked about a report.
pub const WHAT_IS_WRONG: &str = "What is wrong with it?";
pub const IS_SPAM: &str = "It is spam";
pub const SOMETHING_ELSE: &str = "Something else";
pub const DESCRIBE_IT: &str = "Describe what is wrong";

/// Somebody in the account's contacts.
struct Person {
    /// As the sender of the messages is called.
    id: &'static str,
    name: &'static str,
    detail: &'static str,
    seen: Seen,
}

enum Seen {
    Now,
    /// So many minutes ago.
    Ago(i64),
    /// Their network does not say.
    Untold,
}

const fn person(id: &'static str, name: &'static str, detail: &'static str, seen: Seen) -> Person {
    Person { id, name, detail, seen }
}

/// By name.
const PEOPLE: [Person; 17] = [
    person("ana", "Ana", "+1 555 0111", Seen::Now),
    person("bruno", "Bruno", "@bruno", Seen::Now),
    person("carlos", "Carlos", "+1 555 0112", Seen::Ago(3 * 1440)),
    person("elena", "Élena Brandt", "+1 555 0113", Seen::Ago(8)),
    person("ingrid", "Ingrid", "+1 555 0114", Seen::Ago(200)),
    person("inigo", "Íñigo Sáenz", "@inigo", Seen::Ago(45)),
    person("julia", "Julia", "+1 555 0115", Seen::Now),
    person("luis", "Luis", "+1 555 0116", Seen::Ago(25)),
    person("marta", "Marta", "+1 555 0117", Seen::Ago(1500)),
    person("mum", "Mum", "+1 555 0118", Seen::Ago(12)),
    person("nico", "Nico", "+1 555 0119", Seen::Ago(600)),
    person("noor", "Noor", "+1 555 0121", Seen::Untold),
    person("olga", "Olga", "+1 555 0122", Seen::Ago(90)),
    person("pavel", "Pavel", "+1 555 0123", Seen::Ago(30 * 1440)),
    person("petra", "Petra", "@petra", Seen::Ago(5)),
    person("tomas", "Tomas", "+1 555 0124", Seen::Untold),
    person("vera", "Vera", "+1 555 0125", Seen::Ago(70)),
];

fn known(id: &str) -> Option<&'static Person> {
    PEOPLE.iter().find(|person| person.id == id)
}

/// What a network could find somebody by who is not a contact: a number, a user
/// name or a Matrix id.
fn is_address(text: &str) -> bool {
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let is_number = text.starts_with('+') && digits > 6 && text[1..].chars().all(|c| c.is_ascii_digit() || " -()".contains(c));
    is_number || (text.starts_with('@') && text.len() > 3 && !text.contains(char::is_whitespace))
}

/// Who somebody is in a group: the id, the name and what they may do.
type InGroup = (String, String, MemberRole);

#[derive(Serialize, Deserialize, Clone, Default)]
struct Group {
    topic: Option<String>,
    people: Vec<InGroup>,
    /// So many more are in it than can be seen.
    more: u32,
}

impl Group {
    fn role(&self, id: &str) -> Option<MemberRole> {
        self.people.iter().find(|(who, _, _)| who == id).map(|(_, _, role)| *role)
    }
}

/// The groups there are from the start.
fn first_groups(chat: &str) -> Group {
    use MemberRole::*;
    let group = |topic: &str, people: &[(&str, MemberRole)], more| {
        let named = |id: &str| if id == ME.0 { ME.1 } else { known(id).map_or(id, |person| person.name) }.to_string();
        let people = people.iter().map(|(id, role)| (id.to_string(), named(id), *role)).collect();
        Group { topic: Some(topic.to_string()).filter(|topic| !topic.is_empty()), people, more }
    };
    let me = ME.0;
    match chat {
        "family" => {
            let people = [("mum", Owner), (me, Admin), ("carlos", Member), ("elena", Member)];
            group("Dinners, birthdays, and who brings the dessert", &people, 0)
        }
        "wa-neighbours" => {
            let people = [("olga", Owner), ("pavel", Admin), ("ingrid", Member), (me, Member)];
            group("Number 12: repairs, keys and parcels", &people, 0)
        }
        "tg-stargazers" => {
            let topic = "Telescopes, comets and photographs of the night. Ask before you bring a lamp.";
            let mut stars = group(topic, &[("bruno", Owner)], 1241);
            // As it signs its messages.
            stars.people.push((STARGAZER.to_lowercase(), STARGAZER.into(), Admin));
            stars.people.push((me.into(), ME.1.into(), Member));
            stars.people.extend(["inigo", "petra"].map(|id| (id.into(), known(id).unwrap().name.into(), Member)));
            let others = (1..=38).map(|n| (format!("star-{n}"), format!("Observer {n:02}"), Member));
            stars.people.extend(others);
            stars
        }
        "tg-old-flat" => group("", &[("petra", Owner), (me, Member), ("nico", Member)], 0),
        "wa-photos" => group("Everything we photographed last weekend", &[("olga", Owner), ("x", Member), (me, Member)], 0),
        "office" => group("What everybody has to know", &[(me, Owner), ("julia", Admin), ("tomas", Member)], 0),
        "wa-climbing" => group("Thursdays at seven", &[("nico", Owner), ("vera", Member), (me, Member)], 0),
        "tg-recipes" => group("One recipe a day, for people without time", &[], 5210),
        _ => Group::default(),
    }
}

/// Who writes under a name that has no room in a line.
pub const STARGAZER: &str = "🔭 Nebula Fox 🔭 - Telescopes, Comets, & Night Photos - STARGAZERS";

/// What the server knows of an account.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Book {
    /// Chats that were deleted: they are not made anew.
    gone: BTreeSet<String>,
    /// Chats that the user began.
    made: BTreeSet<String>,
    /// Chats of which there is nothing older.
    bare: BTreeSet<String>,
    /// Groups that are not as they were at the start.
    groups: BTreeMap<String, Group>,
    /// People who are blocked.
    blocked: BTreeSet<String>,
    /// Messages that did not go the first time.
    waited: Vec<String>,
}

pub struct People {
    host: HostRef,
    account: String,
    book: Mutex<Book>,
    next: AtomicU64,
}

/// Whom a direct chat is with. The chats there are from the start are named
/// after their network too.
fn other_side(chat: &str) -> &str {
    ["wa-", "tg-", "sg-"].iter().find_map(|network| chat.strip_prefix(network)).unwrap_or(chat)
}

fn is_admin(role: Option<MemberRole>) -> bool {
    matches!(role, Some(MemberRole::Admin | MemberRole::Owner))
}

/// What a network allows for the account, wherever a chat does not say it.
pub fn account_caps() -> Vec<String> {
    let mut caps = caps_of(&Chat::default(), OWN, None);
    caps.extend([cap::NEW_GROUP, cap::ACCOUNT_BLOCKED]);
    caps.into_iter().map(str::to_string).collect()
}

/// The network of what is not of any other.
const OWN: &str = "demo";

/// What can be done in a chat, which is not the same everywhere: `network` is
/// what its messages go through, `role` that of the user in a group.
fn caps_of(chat: &Chat, network: &str, role: Option<MemberRole>) -> Vec<&'static str> {
    let direct = chat.kind == ChatKind::Direct;
    let is_member = chat.membership == Membership::Member;
    let mut caps = vec![cap::CHAT_PIN, cap::CHAT_ARCHIVE, cap::CHAT_MUTE, cap::CHAT_DELETE, cap::INFO_PAGE];
    if network != "signal" {
        // There the marks and what is cleared are of this device alone.
        caps.extend([cap::CHAT_UNREAD, cap::CHAT_CLEAR, cap::CHAT_REPORT, cap::MSG_REPORT]);
    }
    let everywhere = matches!(network, OWN | "telegram");
    if everywhere {
        caps.push(cap::CHAT_DRAFT);
    }
    if direct {
        caps.push(cap::CHAT_BLOCK);
        if everywhere {
            caps.extend([cap::CHAT_CLEAR_ALL, cap::CHAT_DELETE_ALL]);
        }
    } else if is_member {
        caps.push(cap::CHAT_LEAVE);
        if role == Some(MemberRole::Owner) {
            caps.push(cap::CHAT_DELETE_ALL);
        }
        if is_admin(role) {
            caps.extend([cap::ADMIN_NAME, cap::ADMIN_DESCRIPTION, cap::ADMIN_ADD, cap::ADMIN_REMOVE, cap::ADMIN_ROLES]);
        }
    }
    if is_member && !chat.blocked {
        caps.extend([cap::MSG_REACT, cap::MSG_REACT_ANY, cap::MSG_FORWARD]);
    }
    if why_closed(chat).is_none() {
        caps.extend([cap::SEND_TEXT, cap::SEND_PHOTO, cap::SEND_VIDEO, cap::SEND_FILE, cap::SEND_AUDIO, cap::SEND_VOICE]);
        caps.extend([cap::SEND_STICKER, cap::SEND_REPLY, cap::MSG_EDIT, cap::MSG_DELETE_ALL]);
        caps.extend([cap::SEND_FORMAT, cap::SEND_MENTION, cap::SEND_ALBUM, cap::SEND_LOCATION, cap::SEND_CONTACT]);
        caps.extend([cap::SEND_GIF, cap::SEND_VIEW_ONCE, cap::SEND_SPOILER, cap::SEND_QUOTE, cap::SEND_POLL]);
        if network != "signal" {
            caps.extend([cap::SEND_HD, cap::SEND_EVENT]);
        }
        if everywhere {
            caps.extend([cap::SEND_QUIZ, cap::SEND_DICE, cap::SEND_CHECKLIST, cap::SEND_ROUND, cap::SEND_SILENT]);
        }
        if direct {
            caps.extend([cap::CALL_VOICE, cap::CALL_VIDEO]);
        }
    }
    caps
}

/// How long what is written in a chat may be, and how often one may write.
fn limits_of(chat: &Chat, network: &str) -> Option<ChatLimits> {
    let known = chat.limits.clone().unwrap_or_default();
    let (text, caption) = match network {
        "telegram" => (4096, 1024),
        "whatsapp" => (65_536, 1024),
        _ => return chat.limits.clone(),
    };
    let slow_mode = (chat.id == "tg-stargazers").then_some(10);
    Some(ChatLimits { text: Some(text), caption: Some(caption), slow_mode, ..known })
}

/// Why nothing can be written in a chat now.
fn why_closed(chat: &Chat) -> Option<Closed> {
    let closed = |reason: &str, remedy: Option<&str>| {
        Some(Closed { reason: reason.into(), until: None, remedy: remedy.map(str::to_string) })
    };
    match chat {
        Chat { membership: Membership::Left, .. } => closed("not_member", None),
        Chat { blocked: true, .. } => closed("blocked", Some("unblock")),
        Chat { kind: ChatKind::Channel, .. } => closed("channel", None),
        _ => None,
    }
}

/// How a message fails that is sent to such a chat.
pub fn refusal(closed: &Closed) -> SendFailed {
    let (code, why) = match closed.reason.as_str() {
        "not_member" => (fail::NOT_MEMBER, NOT_THERE),
        "blocked" => (fail::BLOCKED, BLOCKED),
        _ => (fail::NOT_ALLOWED, NOT_HERE),
    };
    SendFailed { code, detail: Some(why.into()), retry_at: None }
}

impl People {
    pub fn new(host: HostRef, account: &str) -> Self {
        let book = host.load_secret(account, BOOK).and_then(|book| serde_json::from_str(&book).ok()).unwrap_or_default();
        People { host, account: account.to_string(), book: Mutex::new(book), next: AtomicU64::new(1) }
    }

    /// Changes what the server knows.
    fn note<T>(&self, change: impl FnOnce(&mut Book) -> T) -> T {
        let mut book = lock(&self.book);
        let result = change(&mut book);
        match serde_json::to_string(&*book) {
            Ok(written) => self.host.save_secret(&self.account, BOOK, &written),
            Err(e) => log::error!("[demo] writing down the people: {e}"),
        }
        result
    }

    /// Notes that a message was tried, by a name of its own. No, when it had
    /// been already.
    pub fn is_first_try(&self, message: &str) -> bool {
        self.note(|book| {
            if book.waited.iter().any(|known| known == message) {
                return false;
            }
            if book.waited.len() == WAITED {
                book.waited.remove(0);
            }
            book.waited.push(message.to_string());
            true
        })
    }

    fn stored(&self, chat: &str) -> Result<Chat> {
        self.host.get_chat(&self.account, chat).ok_or_else(|| anyhow!(NO_CHAT))
    }

    /// Whether the user deleted a chat that is there from the start.
    pub fn is_gone(&self, chat: &str) -> bool {
        lock(&self.book).gone.contains(chat)
    }

    /// Whether the server has something older than what a chat began with.
    pub fn has_older(&self, chat: &str) -> bool {
        !lock(&self.book).bare.contains(chat)
    }

    pub fn made(&self) -> Vec<String> {
        lock(&self.book).made.iter().cloned().collect()
    }

    fn group(&self, chat: &str) -> Group {
        lock(&self.book).groups.get(chat).cloned().unwrap_or_else(|| first_groups(chat))
    }

    /// What the messages of a chat go through. An account that was linked as
    /// one of another network has the chats of that one.
    fn network_of<'a>(&'a self, chat: &'a Chat) -> &'a str {
        let own = self.account.rsplit_once('-').map_or(OWN, |(network, _)| network);
        chat.network.as_deref().unwrap_or(own)
    }

    /// Tells of a chat with what it allows as it is now.
    pub fn tell(&self, mut chat: Chat) {
        chat.account = self.account.clone();
        chat.blocked = chat.kind == ChatKind::Direct && lock(&self.book).blocked.contains(other_side(&chat.id));
        chat.closed = why_closed(&chat);
        let role = self.group(&chat.id).role(ME.0);
        let network = self.network_of(&chat);
        let (caps, limits) = (caps_of(&chat, network, role), limits_of(&chat, network));
        chat.limits = limits;
        chat.caps = Some(caps.into_iter().map(str::to_string).collect());
        self.host.upsert_chat(chat);
    }

    /// Changes a chat as the server does, and tells of it.
    pub fn change(&self, chat: &str, change: impl FnOnce(&mut Chat)) -> Result<()> {
        let mut stored = self.stored(chat)?;
        change(&mut stored);
        self.tell(stored);
        Ok(())
    }

    /// Says in a chat what happened there.
    fn say(&self, chat: &str, body: String) {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let notice = Message {
            account: self.account.clone(),
            chat: chat.to_string(),
            id: format!("demo-notice-{}-{n}", now_ms()),
            sender: ME.0.into(),
            sender_name: ME.1.into(),
            ts: now_ms(),
            content: Content::Notice { body },
            ..Default::default()
        };
        self.host.upsert_message(notice, false);
    }

    /// The direct chat with somebody, if there is one.
    fn chat_with(&self, person: &str) -> Option<String> {
        ["", "wa-", "tg-", "sg-"].iter().map(|network| format!("{network}{person}")).find(|chat| {
            self.host.get_chat(&self.account, chat).is_some_and(|chat| chat.kind == ChatKind::Direct)
        })
    }

    fn contact(&self, id: &str, name: &str, detail: &str) -> Contact {
        Contact {
            account: self.account.clone(),
            id: id.into(),
            name: name.into(),
            detail: Some(detail.into()),
            chat: self.chat_with(id),
            ..Default::default()
        }
    }

    pub fn contacts(&self, query: Option<&str>) -> Vec<Contact> {
        let wanted = query.unwrap_or_default().trim().to_lowercase();
        let found = PEOPLE.iter().filter(|p| p.name.to_lowercase().contains(&wanted) || p.detail.to_lowercase().contains(&wanted));
        let mut found: Vec<Contact> = found.map(|p| self.contact(p.id, p.name, p.detail)).collect();
        if found.is_empty() && is_address(&wanted) {
            found.push(self.contact(&wanted, &wanted, &wanted));
        }
        found
    }

    /// The chat with a contact, which is made when there is none.
    pub fn start_chat(&self, contact: &str) -> Result<String> {
        if let Some(chat) = self.chat_with(contact) {
            return Ok(chat);
        }
        let name = match known(contact) {
            Some(person) => person.name,
            None if is_address(contact) => contact,
            None => bail!(BAD_REQUEST),
        };
        self.begin(contact);
        self.tell(Chat { id: contact.into(), name: name.into(), last_ts: now_ms(), ..Default::default() });
        Ok(contact.into())
    }

    /// Notes a chat that the user begins.
    fn begin(&self, chat: &str) {
        self.note(|book| {
            book.gone.remove(chat);
            book.made.insert(chat.into());
            book.bare.insert(chat.into());
        });
    }

    pub fn create_group(&self, name: &str, members: &[String]) -> String {
        let id = format!("group-{}-{}", now_ms(), self.next.fetch_add(1, Ordering::Relaxed));
        let mut group = Group { people: vec![(ME.0.into(), ME.1.into(), MemberRole::Owner)], ..Default::default() };
        let (invite, refused) = Self::admit(&mut group, members);
        self.begin(&id);
        self.note(|book| book.groups.insert(id.clone(), group));
        self.tell(Chat { id: id.clone(), name: name.into(), kind: ChatKind::Group, last_ts: now_ms(), ..Default::default() });
        self.say(&id, format!("{} created the group", ME.1));
        for left_out in invite.iter().chain(&refused) {
            self.say(&id, format!("{} could not be added", known(left_out).map_or("", |person| person.name)));
        }
        id
    }

    /// Lets people into a group. Returns those who have to be invited and those
    /// who cannot come.
    fn admit(group: &mut Group, users: &[String]) -> (Vec<String>, Vec<String>) {
        let (mut invite, mut refused) = (Vec::new(), Vec::new());
        for user in users {
            match user.as_str() {
                INVITED_ONLY => invite.push(user.clone()),
                IN_NO_MORE => refused.push(user.clone()),
                _ if group.role(user).is_some() => {}
                _ => {
                    let name = known(user).map_or(user.as_str(), |person| person.name);
                    group.people.push((user.clone(), name.into(), MemberRole::Member));
                }
            }
        }
        (invite, refused)
    }

    pub fn details(&self, chat: &str) -> Result<ChatDetails> {
        let stored = self.stored(chat)?;
        if stored.kind == ChatKind::Direct {
            let side = other_side(chat);
            let Some(person) = known(side) else {
                return Ok(ChatDetails { address: Some(side.to_string()).filter(|side| is_address(side)), ..Default::default() });
            };
            let (online, last_seen) = match person.seen {
                Seen::Now => (Some(true), None),
                Seen::Ago(minutes) => (Some(false), Some(now_ms() - minutes * MINUTE)),
                Seen::Untold => (None, None),
            };
            return Ok(ChatDetails { address: Some(person.detail.into()), online, last_seen, ..Default::default() });
        }
        let group = self.group(chat);
        let member_count = Some(group.people.len() as u32 + group.more).filter(|count| *count > 0);
        let mut members: Vec<Member> = group.people.into_iter().map(Self::member).collect();
        let rank = |role: MemberRole| match role {
            MemberRole::Owner => 0,
            MemberRole::Admin => 1,
            _ => 2,
        };
        members.sort_by_key(|m| (rank(m.role), m.name.to_lowercase()));
        members.truncate(LISTED);
        Ok(ChatDetails { topic: group.topic, member_count, members, ..Default::default() })
    }

    fn member((id, name, role): InGroup) -> Member {
        let person = known(&id);
        Member {
            name,
            admin: is_admin(Some(role)),
            me: id == ME.0,
            role,
            detail: person.map(|person| person.detail.into()),
            contact: person.is_some(),
            id,
            ..Default::default()
        }
    }

    pub fn administer(&self, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        let mut group = self.group(chat);
        if !is_admin(group.role(ME.0)) {
            bail!(ONLY_ADMINS);
        }
        let mut stored = self.stored(chat)?;
        let mut result = AdminResult::default();
        let mut said = Vec::new();
        // Nobody does anything to the owner, nor to oneself.
        let is_spared = |group: &Group, user: &str| user == ME.0 || group.role(user) == Some(MemberRole::Owner);
        match action {
            AdminAction::Rename { name } => {
                stored.name = name.trim().into();
                said.push(format!("{} changed the name of the group", ME.1));
            }
            AdminAction::Describe { text } => {
                group.topic = Some(text.trim().to_string()).filter(|topic| !topic.is_empty());
                said.push(format!("{} changed the description", ME.1));
            }
            AdminAction::Add { users, .. } => {
                let before = group.people.len();
                let (invite, refused) = Self::admit(&mut group, users);
                said.extend(group.people[before..].iter().map(|(_, name, _)| format!("{} added {name}", ME.1)));
                let person = |id: &String| known(id).map(|p| self.contact(p.id, p.name, p.detail));
                result.invite = invite.iter().filter_map(person).collect();
                result.refused = refused.into_iter().map(|id| (id, TOO_MANY_GROUPS.to_string())).collect();
            }
            // They get it, and nobody comes for now.
            AdminAction::Invite { .. } => {}
            AdminAction::Remove { users, .. } => {
                if users.iter().any(|user| is_spared(&group, user)) {
                    bail!(ONLY_ADMINS);
                }
                let (out, left): (Vec<_>, Vec<_>) = group.people.into_iter().partition(|(id, _, _)| users.contains(id));
                group.people = left;
                said.extend(out.iter().map(|(_, name, _)| format!("{} removed {name}", ME.1)));
            }
            AdminAction::Role { user, role: role @ (MemberRole::Member | MemberRole::Admin), .. } => {
                if is_spared(&group, user) {
                    bail!(ONLY_ADMINS);
                }
                let member = group.people.iter_mut().find(|(id, _, _)| id == user).ok_or_else(|| anyhow!(BAD_REQUEST))?;
                member.2 = *role;
            }
            _ => bail!(NOT_IN_CHAT),
        }
        self.note(|book| book.groups.insert(chat.into(), group));
        self.tell(stored);
        for body in said {
            self.say(chat, body);
        }
        Ok(result)
    }

    /// The server has a chat under another id from now on.
    pub fn move_chat(&self, old: &str, new: &str) {
        self.note(|book| {
            book.gone.insert(old.into());
            book.made.remove(old);
            book.made.insert(new.into());
            if book.bare.remove(old) {
                book.bare.insert(new.into());
            }
            if let Some(group) = book.groups.remove(old) {
                book.groups.insert(new.into(), group);
            }
        });
    }

    /// Takes a chat off the server, for good.
    pub fn delete(&self, chat: &str) {
        self.note(|book| {
            book.gone.insert(chat.into());
            book.made.remove(chat);
            book.groups.remove(chat);
        });
    }

    /// Leaves a group, which stays in the list to be read.
    pub fn leave(&self, chat: &str) -> Result<()> {
        let mut group = self.group(chat);
        group.people.retain(|(id, _, _)| id != ME.0);
        self.note(|book| book.groups.insert(chat.into(), group));
        self.say(chat, format!("{} left the group", ME.1));
        self.change(chat, |c| c.membership = Membership::Left)
    }

    pub fn clear(&self, chat: &str) {
        self.note(|book| book.bare.insert(chat.into()));
    }

    /// Blocks somebody, who may be named by the chat with them.
    pub fn block(&self, user: &str, blocked: bool) {
        let person = other_side(user);
        self.note(|book| if blocked { book.blocked.insert(person.into()) } else { book.blocked.remove(person) });
        if let Some(chat) = self.chat_with(person) {
            let _ = self.change(&chat, |_| {});
        }
    }

    /// The next step of a report. WhatsApp asks nothing.
    pub fn report(&self, chat: &str, option: Option<&str>, text: Option<&str>) -> Result<ReportStep> {
        let ask = |title: &str| ReportStep { title: Some(title.into()), ..Default::default() };
        let said = text.is_some_and(|text| !text.trim().is_empty());
        Ok(match option {
            _ if self.network_of(&self.stored(chat)?) == "whatsapp" => ReportStep { done: true, ..Default::default() },
            None => {
                let options = [("spam", IS_SPAM), ("other", SOMETHING_ELSE)].map(|(id, label)| (id.to_string(), label.to_string()));
                ReportStep { options: options.into(), ..ask(WHAT_IS_WRONG) }
            }
            Some("other") if !said => ReportStep { ask_text: true, ..ask(DESCRIBE_IT) },
            Some("spam" | "other") => ReportStep { done: true, ..Default::default() },
            Some(_) => bail!(BAD_REQUEST),
        })
    }
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::sync::Arc;

    use confluence_core::backend::Host;
    use confluence_core::ipc::{Reply, Request};
    use serde_json::json;

    use super::*;
    use crate::demo::tests::link;
    use crate::hub::Hub;
    use crate::hub::tests::hub;
    use crate::stickers::tests::ENV;

    const ADMIN: [&str; 5] = [cap::ADMIN_ADD, cap::ADMIN_DESCRIPTION, cap::ADMIN_NAME, cap::ADMIN_REMOVE, cap::ADMIN_ROLES];

    async fn ask(hub: &Arc<Hub>, kind: &str, chat: &str, rest: serde_json::Value) -> std::result::Result<Reply, String> {
        let mut request = json!({"method": kind, "account": "demo-1", "chat": chat});
        request.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        match hub.handle(serde_json::from_value::<Request>(request).unwrap()).await {
            Reply::Error { message } => Err(message),
            reply => Ok(reply),
        }
    }

    fn at(hub: &Hub, chat: &str) -> Chat {
        hub.get_chat("demo-1", chat).expect(chat)
    }

    fn admin_names(chat: &Chat) -> Vec<&str> {
        chat.caps.iter().flatten().map(String::as_str).filter(|name| name.starts_with("admin.")).collect()
    }

    async fn details(hub: &Arc<Hub>, chat: &str) -> ChatDetails {
        let Reply::ChatDetails { details } = ask(hub, "chat_details", chat, json!({})).await.unwrap() else { panic!() };
        details
    }

    async fn administer(hub: &Arc<Hub>, chat: &str, action: serde_json::Value) -> std::result::Result<AdminResult, String> {
        match ask(hub, "administer", chat, json!({"action": action})).await? {
            Reply::Admin { result } => Ok(result),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn what_the_demo_says_can_be_translated() {
        let texts = include_str!("../TEXTS.md");
        let about_groups = [TOO_MANY_GROUPS, ONLY_ADMINS, NOT_THERE, BLOCKED, NOT_HERE];
        for text in about_groups.into_iter().chain([WHAT_IS_WRONG, IS_SPAM, SOMETHING_ELSE, DESCRIBE_IT]) {
            assert!(texts.contains(&format!("\n{text}\t")), "{text}");
        }
    }

    #[test]
    fn a_stranger_is_found_by_an_address() {
        assert!(is_address("+1 555 0199") && is_address("@somebody") && is_address("@somebody:example.org"));
        assert!(!is_address("+12") && !is_address("somebody") && !is_address("@a b c"));
    }

    #[tokio::test]
    async fn the_demo_has_people() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("people");
        link(&hub).await;
        let contacts = async |query: Option<&str>| {
            let Reply::Contacts { contacts } = ask(&hub, "list_contacts", "", json!({"query": query})).await.unwrap() else { panic!() };
            contacts
        };
        let all = contacts(None).await;
        assert_eq!(all.len(), PEOPLE.len());
        let marta = contacts(Some("mart")).await;
        assert_eq!((marta.len(), marta[0].chat.as_deref()), (1, Some("wa-marta")));
        assert_eq!(contacts(Some("0113")).await[0].name, "Élena Brandt");
        assert!(contacts(Some("nobody of that name")).await.is_empty());
        assert_eq!(contacts(Some("+1 555 0199")).await[0].name, "+1 555 0199");

        // The chat there is, and one that is made.
        let start = async |contact: &str| {
            let Reply::Chat { chat, .. } = ask(&hub, "start_chat", "", json!({"contact": contact})).await.unwrap() else { panic!() };
            chat
        };
        assert_eq!(start("marta").await.id, "wa-marta");
        let bruno = start("bruno").await;
        assert_eq!((bruno.id.as_str(), bruno.name.as_str(), bruno.kind), ("bruno", "Bruno", ChatKind::Direct));
        assert_eq!(contacts(Some("bruno")).await[0].chat.as_deref(), Some("bruno"));
        assert!(ask(&hub, "start_chat", "", json!({"contact": "who"})).await.is_err());

        let luis = details(&hub, "luis").await;
        assert!(luis.online == Some(false) && luis.last_seen.is_some_and(|seen| seen < now_ms()) && luis.members.is_empty());
        assert_eq!(luis.address.as_deref(), Some("+1 555 0116"));
        assert_eq!(details(&hub, "ana").await.online, Some(true));
        let family = details(&hub, "family").await;
        assert!(family.topic.is_some() && family.member_count == Some(4));
        let of_family: Vec<_> = family.members.iter().map(|m| (m.id.as_str(), m.role, m.admin, m.me)).collect();
        use MemberRole::*;
        let expected =
            [("mum", Owner, true, false), (ME.0, Admin, true, true), ("carlos", Member, false, false), ("elena", Member, false, false)];
        assert_eq!(of_family, expected);
        // Enough of them to look for one, and more than are told of.
        let stars = details(&hub, "tg-stargazers").await;
        assert!(stars.members.len() > 20 && stars.member_count.unwrap() > stars.members.len() as u32);
        // Whoever writes there is among them.
        for chat in ["family", "wa-neighbours", "tg-stargazers", "tg-old-flat"] {
            let there = details(&hub, chat).await.members;
            for message in lock(&hub.store).messages("demo-1", chat, None, 500).unwrap().0 {
                assert!(there.iter().any(|m| m.id == message.sender), "{chat}: {}", message.sender);
            }
        }
    }

    #[tokio::test]
    async fn the_demo_group_one_administers_has_the_names_for_it() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("people-admin");
        link(&hub).await;
        assert_eq!(admin_names(&at(&hub, "family")), ADMIN);
        for chat in ["wa-neighbours", "tg-stargazers", "tg-old-flat", "ana"] {
            assert!(admin_names(&at(&hub, chat)).is_empty(), "{chat}");
        }
        assert!(at(&hub, "tg-old-flat").archived);
        let why = administer(&hub, "wa-neighbours", json!({"do": "rename", "name": "Mine"})).await.unwrap_err();
        assert_eq!(why, NOT_IN_CHAT);

        let family = "family";
        administer(&hub, family, json!({"do": "rename", "name": "The family"})).await.unwrap();
        administer(&hub, family, json!({"do": "describe", "text": "Us"})).await.unwrap();
        assert_eq!((at(&hub, family).name.as_str(), details(&hub, family).await.topic.as_deref()), ("The family", Some("Us")));
        let result = administer(&hub, family, json!({"do": "add", "users": ["olga", "vera", "petra"]})).await.unwrap();
        let invite: Vec<_> = result.invite.iter().map(|c| (c.account.as_str(), c.id.as_str(), c.name.as_str())).collect();
        assert_eq!(invite, [("demo-1", "vera", "Vera")]);
        assert_eq!(result.refused, [("petra".to_string(), TOO_MANY_GROUPS.to_string())]);
        administer(&hub, family, json!({"do": "invite", "users": ["vera"]})).await.unwrap();
        administer(&hub, family, json!({"do": "role", "user": "olga", "role": "admin"})).await.unwrap();
        administer(&hub, family, json!({"do": "remove", "users": ["carlos"]})).await.unwrap();
        let members = details(&hub, family).await.members;
        let ids: Vec<_> = members.iter().map(|m| (m.id.as_str(), m.admin)).collect();
        assert_eq!(ids, [("mum", true), (ME.0, true), ("olga", true), ("elena", false)]);
        // Nobody does that to the owner.
        assert_eq!(administer(&hub, family, json!({"do": "remove", "users": ["mum"]})).await.unwrap_err(), ONLY_ADMINS);
        let last = lock(&hub.store).newest_message("demo-1", family).unwrap().unwrap();
        assert_eq!(last.content.preview(), "Demo removed Carlos");

        // One that is made belongs to who made it.
        let request = json!({"name": "Trip", "members": ["ana", "vera"]});
        let Reply::Chat { chat, .. } = ask(&hub, "create_group", "", request).await.unwrap() else { panic!() };
        assert_eq!((chat.name.as_str(), chat.kind, admin_names(&chat).len()), ("Trip", ChatKind::Group, 5));
        let made = details(&hub, &chat.id).await;
        assert_eq!(made.members.iter().map(|m| (m.id.as_str(), m.role)).collect::<Vec<_>>(), [
            (ME.0, MemberRole::Owner),
            ("ana", MemberRole::Member)
        ]);
        ask(&hub, "delete_chat", &chat.id, json!({"for_everyone": true})).await.unwrap();
        assert!(hub.get_chat("demo-1", &chat.id).is_none());
    }

    #[tokio::test]
    async fn the_demo_remembers_what_was_done_to_a_chat() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("people-chats");
        link(&hub).await;
        let done = async |kind: &str, chat: &str, rest| ask(&hub, kind, chat, rest).await.unwrap_or_else(|e| panic!("{kind}: {e}"));
        done("set_chat_pinned", "ana", json!({"pinned": true})).await;
        done("set_chat_archived", "ana", json!({"archived": true})).await;
        done("set_chat_unread", "ana", json!({"unread": true})).await;
        let ana = at(&hub, "ana");
        assert!(ana.pinned && ana.archived && ana.marked_unread);
        done("clear_chat", "ana", json!({})).await;
        let written = |chat: &str| lock(&hub.store).messages("demo-1", chat, None, 500).unwrap().0.len();
        assert_eq!(written("ana"), 0);
        // Nothing of it comes from before either.
        done("load_older", "ana", json!({})).await;
        assert_eq!(written("ana"), 0);
        assert_eq!(ask(&hub, "load_older", "broken", json!({})).await.unwrap_err(), "Connection lost");

        // Signal keeps no marks: they are of this device.
        let caps = at(&hub, "sg-noor").caps.unwrap();
        assert!(!caps.contains(&cap::CHAT_UNREAD.to_string()) && caps.contains(&cap::CHAT_BLOCK.to_string()));
        done("set_chat_unread", "sg-noor", json!({"unread": true})).await;
        assert!(at(&hub, "sg-noor").marked_unread);

        // A group that was left can be read, and then deleted.
        done("leave_chat", "wa-neighbours", json!({"delete": false})).await;
        let group = at(&hub, "wa-neighbours");
        assert_eq!((group.membership, group.closed.unwrap().reason.as_str()), (Membership::Left, "not_member"));
        assert!(!details(&hub, "wa-neighbours").await.members.iter().any(|m| m.me));
        assert!(!group.caps.unwrap().iter().any(|name| name == cap::SEND_TEXT || name == cap::CHAT_LEAVE));
        done("delete_chat", "wa-neighbours", json!({})).await;
        done("leave_chat", "tg-old-flat", json!({"delete": true})).await;

        // Nothing goes to somebody who is blocked.
        done("set_blocked", "", json!({"user": "luis", "blocked": true})).await;
        let luis = at(&hub, "luis");
        assert!(luis.blocked && luis.closed.unwrap().remedy.as_deref() == Some("unblock"));
        assert_eq!(ask(&hub, "send_text", "luis", json!({"body": "hello"})).await.unwrap_err(), BLOCKED);

        let step = async |chat: &str, rest| {
            let Reply::Report { step } = done("report", chat, rest).await else { panic!() };
            step
        };
        assert!(step("wa-marta", json!({"messages": []})).await.done);
        assert_eq!(step("tg-stargazers", json!({"messages": []})).await.options.len(), 2);
        assert!(step("tg-stargazers", json!({"messages": [], "option": "other"})).await.ask_text);
        assert!(step("tg-stargazers", json!({"messages": [], "option": "other", "text": "it is"})).await.done);

        // All of this is as it was when the account connects again.
        crate::demo::restore(hub.clone(), Arc::downgrade(&hub), "demo-1").await.unwrap().connect().await.unwrap();
        for gone in ["wa-neighbours", "tg-old-flat"] {
            assert!(hub.get_chat("demo-1", gone).is_none(), "{gone}");
        }
        assert!(at(&hub, "luis").blocked && at(&hub, "ana").pinned && written("ana") == 0);
        done("set_blocked", "", json!({"user": "luis", "blocked": false})).await;
        assert!(at(&hub, "luis").closed.is_none());
    }
}
