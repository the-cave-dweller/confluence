//! What the account and each of its chats allow, how much of it, and why
//! nothing can be written in a chat.
//!
//! The rules know everything WhatsApp has. A capability is told once something
//! here carries it out: `BUILT` lists those, and whoever builds another one
//! puts its name there.

use confluence_core::model::*;

use crate::gates::Gates;

/// What something here carries out with people and groups, by name.
const BUILT: &[&str] = &[
    cap::ADMIN_ADD,
    cap::ADMIN_DESCRIPTION,
    cap::ADMIN_LINK,
    cap::ADMIN_MY_TAG,
    cap::ADMIN_NAME,
    cap::ADMIN_PICTURE,
    cap::ADMIN_REMOVE,
    cap::ADMIN_ROLES,
    cap::CHAT_ARCHIVE,
    cap::CHAT_BLOCK,
    cap::CHAT_CLEAR,
    cap::CHAT_DELETE,
    cap::CHAT_LEAVE,
    cap::CHAT_MUTE,
    cap::CHAT_MUTE_EVERYONE,
    cap::CHAT_PIN,
    cap::CHAT_REPORT,
    cap::CHAT_UNREAD,
    cap::INFO_MEMBERS,
    cap::INFO_PAGE,
    cap::INFO_PRESENCE,
    cap::MSG_DELETE_ALL,
    cap::MSG_DELETE_ME,
    cap::MSG_DELETE_OTHERS,
    cap::MSG_EDIT,
    cap::MSG_REACT,
    cap::MSG_REACT_ANY,
    cap::SEND_AUDIO,
    cap::SEND_FILE,
    cap::SEND_FORMAT,
    cap::SEND_MENTION,
    cap::SEND_PHOTO,
    cap::SEND_REPLY,
    cap::SEND_REPLY_CHAT,
    cap::SEND_STICKER,
    cap::SEND_TEXT,
    cap::SEND_VIDEO,
    cap::SEND_VOICE,
];
/// The same in channels, where most of it is another request.
const BUILT_IN_CHANNELS: &[&str] = &[cap::CHAT_MUTE, cap::CHAT_PIN, cap::CHAT_UNREAD];
/// The same for the account as a whole.
const BUILT_FOR_ACCOUNT: &[&str] =
    &[cap::ACCOUNT_PROXY, cap::CONTACTS_EDIT, cap::NEW_GROUP, cap::NEW_JOIN, cap::SEND_TOKEN];

/// Bytes of the largest file.
const FILE: u64 = 2_000_000_000;
/// Chats pinned at once, and channels, which are counted apart.
pub const PINNED: u32 = 3;
pub const PINNED_CHANNELS: u32 = 2;
/// Seconds after sending in which a message is edited, and deleted for
/// everybody. The others ignore what comes later, without a word: here it
/// would look done. They allow some more, for what is on its way.
pub const EDIT_WINDOW: u32 = 15 * 60;
pub const DELETE_WINDOW: u32 = 60 * 60 * 60;
/// Both of them in a channel.
const WINDOW_IN_CHANNELS: u32 = 30 * DAY;
/// Most people a call reaches, besides me.
const CALLED: u32 = 31;

const DAY: u32 = 24 * 60 * 60;

/// What is known of the account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountFacts {
    /// It is a business.
    pub business: bool,
    /// The server lists programs to write to.
    pub bots: bool,
}

/// What is known of a chat. What nobody said yet is never taken for a no: the
/// network still answers for itself.
#[derive(Clone, Debug, Default)]
pub struct ChatFacts {
    pub kind: ChatKind,
    /// The chat with myself.
    pub mine: bool,
    /// Whether I am in the group or follow the channel.
    pub membership: Membership,
    pub role: MemberRole,
    /// How many are in the group, me among them.
    pub size: Option<u32>,
    pub settings: ChatSettings,
    /// One of `shape`, or nothing.
    pub shape: &'static str,
    /// The network closed the group.
    pub ended: bool,
    /// Only the account's phone may write here.
    pub phone_only: bool,
    pub blocked: bool,
    /// Messages go away by themselves here.
    pub timer: bool,
    /// The channel takes reactions, and any of them.
    pub reacts: bool,
    pub reacts_any: bool,
    /// The invitation to the channel is known.
    pub invitation: bool,
    /// The business sells things.
    pub catalogue: bool,
    pub gates: Gates,
}

impl ChatFacts {
    /// Whether I may do what admins do.
    pub fn is_admin(&self) -> bool {
        self.membership == Membership::Member && matches!(self.role, MemberRole::Admin | MemberRole::Owner)
    }

    fn is_owner(&self) -> bool {
        self.membership == Membership::Member && self.role == MemberRole::Owner
    }

    /// Whether only admins write.
    fn is_announce(&self) -> bool {
        self.settings.send == Some(Who::Admins)
    }

    /// Whether only admins change the group and what is in it.
    fn is_locked(&self) -> bool {
        self.settings.edit_info == Some(Who::Admins)
    }

    /// Whether a call can be made: not too many people, and not where only
    /// admins speak.
    fn can_call(&self) -> bool {
        let others = self.size.map(|n| n.saturating_sub(1));
        others.is_some_and(|n| (1..=CALLED).contains(&n)) && (!self.is_announce() || self.is_admin())
    }
}

/// Everything the account can do.
pub fn account_caps(gates: &Gates, facts: &AccountFacts) -> Vec<&'static str> {
    let mut caps = vec![
        cap::SEND_TOKEN,
        cap::ACCOUNT_PROXY,
        cap::ACCOUNT_PROFILE,
        cap::ACCOUNT_PRIVACY,
        cap::ACCOUNT_OPTIONS,
        cap::ACCOUNT_BLOCKED,
        cap::ACCOUNT_STARRED,
        cap::ACCOUNT_HISTORY,
        cap::CONTACTS_EDIT,
        cap::NEW_GROUP,
        cap::NEW_CHANNEL,
        cap::NEW_COMMUNITY,
        cap::NEW_JOIN,
        cap::FOLDERS,
        cap::FOLDERS_EDIT,
        cap::STORIES_VIEW,
        cap::STORIES_POST,
        cap::STORIES_VIEWERS,
        cap::CALL_VOICE,
        cap::CALL_VIDEO,
        cap::CALL_UPGRADE,
        cap::CALL_LINK,
    ];
    if facts.business {
        caps.extend([cap::ACCOUNT_BUSINESS, cap::QUICK_REPLIES]);
    }
    if facts.bots {
        caps.push(cap::BOTS);
    }
    caps.extend(gates.caps());
    caps
}

/// What the service is told of the account.
pub fn told_of_account(gates: &Gates, facts: &AccountFacts) -> Vec<String> {
    told(account_caps(gates, facts), BUILT_FOR_ACCOUNT)
}

pub fn account_limits() -> AccountLimits {
    AccountLimits {
        pinned_chats: Some(PINNED),
        folders: Some(20),
        forward_chats: Some(5),
        group_name: Some(100),
        group_description: Some(2048),
        file: Some(FILE),
        // The address book has no note, no picture of one's own and no word on
        // who sees one's number.
        contact_fields: vec!["last".into()],
        ..AccountLimits::default()
    }
}

fn told(caps: Vec<&'static str>, built: &[&str]) -> Vec<String> {
    caps.into_iter().filter(|cap| built.contains(cap)).map(str::to_string).collect()
}

/// What the service is told of a chat.
pub fn told_of_chat(facts: &ChatFacts) -> Vec<String> {
    told(chat_caps(facts), if facts.kind == ChatKind::Channel { BUILT_IN_CHANNELS } else { BUILT })
}

/// Everything a chat allows me to do now, in the order of the alphabet.
pub fn chat_caps(facts: &ChatFacts) -> Vec<&'static str> {
    let (direct, group, channel) =
        (facts.kind == ChatKind::Direct, facts.kind == ChatKind::Group, facts.kind == ChatKind::Channel);
    let person = direct && !facts.mine;
    let talk = !channel;
    let open = standing(facts).1.is_none();
    let inside = facts.membership == Membership::Member;
    let (admin, owner) = (facts.is_admin(), facts.is_owner());
    let community = facts.shape == shape::COMMUNITY;
    // What everybody may do there where the group says so.
    let everybody = |who: Option<Who>| admin || (inside && who == Some(Who::Everyone));
    let called = if group { facts.can_call() } else { person };

    let mut caps: Vec<&'static str> = Vec::new();
    let mut put = |when: bool, names: &[&'static str]| {
        if when {
            caps.extend(names);
        }
    };

    put(true, &[cap::CHAT_PIN, cap::CHAT_MUTE, cap::CHAT_UNREAD, cap::CHAT_FOLDER]);
    put(talk, &[cap::CHAT_ARCHIVE, cap::CHAT_CLEAR, cap::CHAT_DELETE]);
    put(owner && (channel || community), &[cap::CHAT_DELETE_ALL]);
    // A community is left as a whole, its announcements with it.
    let leaves = inside || facts.membership == Membership::Requested;
    put(leaves && (channel || (group && facts.shape.is_empty())), &[cap::CHAT_LEAVE]);
    put(person, &[cap::CHAT_BLOCK]);
    put(person || group, &[cap::CHAT_REPORT, cap::CHAT_LOCK, cap::CHAT_LOOK, cap::MSG_REPORT]);
    put(group, &[cap::CHAT_MUTE_EVERYONE]);

    put(open || (channel && admin), &[cap::SEND_TEXT, cap::SEND_FORMAT, cap::SEND_POLL]);
    put(talk && open, &[
        cap::SEND_REPLY,
        cap::SEND_REPLY_CHAT,
        cap::SEND_PHOTO,
        cap::SEND_VIDEO,
        cap::SEND_FILE,
        cap::SEND_AUDIO,
        cap::SEND_VOICE,
        cap::SEND_ROUND,
        cap::SEND_STICKER,
        cap::SEND_GIF,
        cap::SEND_ALBUM,
        cap::SEND_VIEW_ONCE,
        cap::SEND_SPOILER,
        cap::SEND_HD,
        cap::SEND_LOCATION,
        cap::SEND_CONTACT,
        cap::SEND_EVENT,
        cap::SEND_PACK,
        cap::SEND_PREVIEW,
        cap::SEND_QUIZ,
        cap::MSG_REACT,
        cap::MSG_REACT_ANY,
    ]);
    put(group && open, &[cap::SEND_MENTION]);
    put(talk && open && facts.gates.schedule, &[cap::SEND_SCHEDULE]);
    put(channel && facts.reacts, &[cap::MSG_REACT]);
    put(channel && facts.reacts_any, &[cap::MSG_REACT_ANY]);

    put(talk || admin, &[cap::MSG_EDIT, cap::MSG_DELETE_ALL]);
    put(talk, &[cap::MSG_DELETE_ME, cap::MSG_STAR, cap::MSG_INFO]);
    put(true, &[cap::MSG_FORWARD]);
    put(admin && !direct, &[cap::MSG_DELETE_OTHERS]);
    let pins = direct || admin || !(facts.is_locked() || facts.is_announce());
    put(talk && open && pins, &[cap::MSG_PIN]);
    put(talk && facts.timer, &[cap::MSG_KEEP]);
    put(channel && facts.invitation, &[cap::MSG_LINK]);

    put(true, &[cap::INFO_PAGE, cap::INFO_SHARED]);
    put(group || admin, &[cap::INFO_MEMBERS]);
    put(person, &[cap::INFO_COMMON, cap::INFO_SECURITY_CODE, cap::INFO_PRESENCE]);
    put(person && facts.catalogue, &[cap::INFO_CATALOGUE]);

    let edits = if group { everybody(facts.settings.edit_info) } else { admin };
    put(!direct && edits, &[cap::ADMIN_NAME, cap::ADMIN_DESCRIPTION, cap::ADMIN_PICTURE]);
    put(group && everybody(facts.settings.add_members), &[cap::ADMIN_ADD]);
    put(group && admin, &[cap::ADMIN_REMOVE, cap::ADMIN_ROLES, cap::ADMIN_SETTINGS, cap::ADMIN_LINK]);
    put(group && inside, &[cap::ADMIN_MY_TAG]);
    put(group && admin && facts.settings.approval == Some(true), &[cap::ADMIN_REQUESTS]);
    put(group && admin && facts.settings.admin_reports == Some(true), &[cap::ADMIN_REPORTS]);
    put(admin && community, &[cap::ADMIN_CHILDREN]);
    put(direct || (group && edits), &[cap::ADMIN_DISAPPEARING]);
    put(channel && owner, &[cap::ADMIN_ROLES, cap::ADMIN_TRANSFER]);

    put(talk && open && called, &[cap::CALL_VOICE, cap::CALL_VIDEO, cap::CALL_UPGRADE]);
    put(group && open && called, &[cap::CALL_GROUP, cap::CALL_SCREEN]);

    caps.sort_unstable();
    caps.dedup();
    caps
}

pub fn chat_limits(facts: &ChatFacts) -> ChatLimits {
    let channel = facts.kind == ChatKind::Channel;
    let parts: &[&str] = if channel { &[] } else { &["anonymous", "ends", "open"] };
    let limits = ChatLimits {
        text: Some(65_536),
        caption: Some(1024),
        file: Some(FILE),
        album: Some(100),
        edit_window: Some(if channel { WINDOW_IN_CHANNELS } else { EDIT_WINDOW }),
        delete_window: Some(if channel { WINDOW_IN_CHANNELS } else { DELETE_WINDOW }),
        delete_others_window: Some(DELETE_WINDOW),
        reactions_each: Some(1),
        poll_options: Some(12),
        pinned_messages: Some(3),
        pin_durations: vec![DAY, 7 * DAY, 30 * DAY],
        disappearing: vec![DAY, 7 * DAY, 90 * DAY],
        poll_parts: parts.iter().map(|part| part.to_string()).collect(),
        ..ChatLimits::default()
    };
    if channel || !facts.gates.schedule {
        return limits;
    }
    let files: &[&str] = if facts.gates.schedule_files { &["image", "video", "gif"] } else { &[] };
    ChatLimits {
        schedule_min: Some(600),
        schedule_max: Some(14 * DAY),
        schedule_kinds: ["text"].iter().chain(files).map(|kind| kind.to_string()).collect(),
        ..limits
    }
}

/// Whether I am in a chat, and why nothing can be written there. Of several
/// reasons the one that has to go first is told.
pub fn standing(facts: &ChatFacts) -> (Membership, Option<Closed>) {
    let closed = |reason: &str, remedy: Option<&str>| {
        Some(Closed { reason: reason.into(), remedy: remedy.map(str::to_string), ..Closed::default() })
    };
    let why = match facts.membership {
        Membership::Requested => closed("not_member", None),
        Membership::Visitor => closed("not_member", Some("join")),
        Membership::Member if !facts.ended => {
            if facts.phone_only {
                closed("phone_only", None)
            } else if facts.blocked {
                closed("blocked", Some("unblock"))
            } else if facts.kind == ChatKind::Group && facts.is_announce() && !facts.is_admin() {
                closed("admins_only", None)
            } else if facts.kind == ChatKind::Channel && !facts.is_admin() {
                closed("channel", None)
            } else {
                None
            }
        }
        _ => closed("not_member", None),
    };
    (facts.membership, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct() -> ChatFacts {
        ChatFacts::default()
    }

    fn group(role: MemberRole) -> ChatFacts {
        ChatFacts { kind: ChatKind::Group, role, size: Some(5), ..ChatFacts::default() }
    }

    fn channel(role: MemberRole) -> ChatFacts {
        ChatFacts { kind: ChatKind::Channel, role, ..ChatFacts::default() }
    }

    fn announce(facts: ChatFacts) -> ChatFacts {
        ChatFacts { settings: ChatSettings { send: Some(Who::Admins), ..facts.settings.clone() }, ..facts }
    }

    fn has(facts: &ChatFacts, cap: &str) -> bool {
        chat_caps(facts).contains(&cap)
    }

    #[test]
    fn account_caps_table() {
        let caps = account_caps(&Gates::default(), &AccountFacts::default());
        for name in [cap::ACCOUNT_PRIVACY, cap::STORIES_POST, cap::CALL_LINK] {
            assert!(caps.contains(&name), "{name}");
        }
        // Names of what other networks have.
        for other in [cap::ACCOUNT_USERNAME, cap::ACCOUNT_SESSIONS, cap::ACCOUNT_PASSWORD, cap::ACCOUNT_PHONE] {
            assert!(!caps.contains(&other), "{other}");
        }
        let all = account_caps(&Gates::default(), &AccountFacts { business: true, bots: true });
        assert_eq!(all.len(), caps.len() + 3);
        // Told is only what is carried out, whatever the server allows.
        let gates = Gates { schedule: true, schedule_files: true, assign: true };
        assert!(account_caps(&gates, &AccountFacts::default()).contains(&cap::SEND_SCHEDULE));
        let told = [cap::SEND_TOKEN, cap::ACCOUNT_PROXY, cap::CONTACTS_EDIT, cap::NEW_GROUP, cap::NEW_JOIN];
        assert_eq!(told_of_account(&gates, &AccountFacts::default()), told);
        let limits = account_limits();
        assert_eq!((limits.pinned_chats, limits.folders, limits.forward_chats), (Some(3), Some(20), Some(5)));
        assert_eq!((limits.group_name, limits.group_description), (Some(100), Some(2048)));
        assert_eq!((limits.file, limits.favorite_stickers), (Some(2_000_000_000), None));
    }

    #[test]
    fn a_plain_account_has_no_business_page() {
        let caps = |business| account_caps(&Gates::default(), &AccountFacts { business, bots: false });
        for name in [cap::ACCOUNT_BUSINESS, cap::QUICK_REPLIES] {
            assert!(!caps(false).contains(&name) && caps(true).contains(&name), "{name}");
        }
        assert!(!caps(true).contains(&cap::BOTS));
    }

    #[test]
    fn caps_table() {
        let person = direct();
        let (member, admin) = (group(MemberRole::Member), group(MemberRole::Admin));
        let (follower, owner) = (channel(MemberRole::Member), channel(MemberRole::Owner));
        // Of each name, whether a person, a member and an admin of a group, a
        // follower and the owner of a channel have it.
        let rows: &[(&str, [bool; 5])] = &[
            (cap::CHAT_ARCHIVE, [true, true, true, false, false]),
            (cap::CHAT_CLEAR, [true, true, true, false, false]),
            (cap::CHAT_DELETE, [true, true, true, false, false]),
            (cap::CHAT_PIN, [true; 5]),
            (cap::CHAT_MUTE, [true; 5]),
            (cap::CHAT_UNREAD, [true; 5]),
            (cap::CHAT_FOLDER, [true; 5]),
            (cap::CHAT_DELETE_ALL, [false, false, false, false, true]),
            (cap::CHAT_LEAVE, [false, true, true, true, true]),
            (cap::CHAT_BLOCK, [true, false, false, false, false]),
            (cap::CHAT_REPORT, [true, true, true, false, false]),
            (cap::CHAT_LOCK, [true, true, true, false, false]),
            (cap::CHAT_MUTE_EVERYONE, [false, true, true, false, false]),
            (cap::SEND_TEXT, [true, true, true, false, true]),
            (cap::SEND_FORMAT, [true, true, true, false, true]),
            (cap::SEND_POLL, [true, true, true, false, true]),
            (cap::SEND_REPLY, [true, true, true, false, false]),
            (cap::SEND_MENTION, [false, true, true, false, false]),
            (cap::SEND_PHOTO, [true, true, true, false, false]),
            (cap::SEND_QUIZ, [true, true, true, false, false]),
            (cap::MSG_REACT, [true, true, true, false, false]),
            (cap::MSG_EDIT, [true, true, true, false, true]),
            (cap::MSG_DELETE_ALL, [true, true, true, false, true]),
            (cap::MSG_DELETE_ME, [true, true, true, false, false]),
            (cap::MSG_DELETE_OTHERS, [false, false, true, false, true]),
            (cap::MSG_FORWARD, [true; 5]),
            (cap::MSG_PIN, [true, true, true, false, false]),
            (cap::MSG_KEEP, [false; 5]),
            (cap::INFO_PAGE, [true; 5]),
            (cap::INFO_MEMBERS, [false, true, true, false, true]),
            (cap::INFO_PRESENCE, [true, false, false, false, false]),
            (cap::ADMIN_NAME, [false, false, true, false, true]),
            (cap::ADMIN_ADD, [false, false, true, false, false]),
            (cap::ADMIN_ROLES, [false, false, true, false, true]),
            (cap::ADMIN_MY_TAG, [false, true, true, false, false]),
            (cap::ADMIN_DISAPPEARING, [true, false, true, false, false]),
            (cap::ADMIN_TRANSFER, [false, false, false, false, true]),
            (cap::CALL_VOICE, [true, true, true, false, false]),
            (cap::CALL_GROUP, [false, true, true, false, false]),
        ];
        let columns = [&person, &member, &admin, &follower, &owner].map(chat_caps);
        for (name, wanted) in rows {
            let got = [0, 1, 2, 3, 4].map(|at: usize| columns[at].contains(name));
            assert_eq!(got, *wanted, "{name}");
        }

        // What the state of the chat adds or takes away.
        for closed in [ChatFacts { blocked: true, ..direct() }, ChatFacts { phone_only: true, ..direct() }] {
            for name in [cap::SEND_TEXT, cap::MSG_REACT, cap::MSG_PIN, cap::CALL_VOICE] {
                assert!(!has(&closed, name), "{name}");
            }
            assert!(has(&closed, cap::CHAT_BLOCK) && has(&closed, cap::MSG_DELETE_ME));
        }
        let myself = ChatFacts { mine: true, shape: shape::SAVED, ..direct() };
        let others = [cap::CHAT_BLOCK, cap::CHAT_REPORT, cap::CHAT_LOCK, cap::CHAT_LOOK, cap::INFO_PRESENCE];
        for name in others.into_iter().chain([cap::CALL_VOICE]) {
            assert!(!has(&myself, name), "{name}");
        }
        assert!(has(&myself, cap::SEND_TEXT) && has(&myself, cap::CHAT_PIN));
        let left = ChatFacts { membership: Membership::Left, ..group(MemberRole::Admin) };
        assert!(!has(&left, cap::CHAT_LEAVE) && !has(&left, cap::SEND_TEXT) && !has(&left, cap::ADMIN_NAME));
        assert!(has(&left, cap::CHAT_DELETE));
        assert!(has(&ChatFacts { membership: Membership::Requested, ..group(MemberRole::Member) }, cap::CHAT_LEAVE));
        assert!(has(&ChatFacts { timer: true, ..direct() }, cap::MSG_KEEP));
        let locked = ChatSettings { edit_info: Some(Who::Admins), ..ChatSettings::default() };
        assert!(!has(&ChatFacts { settings: locked.clone(), ..group(MemberRole::Member) }, cap::MSG_PIN));
        assert!(has(&ChatFacts { settings: locked, ..group(MemberRole::Admin) }, cap::MSG_PIN));
        let everyone = Some(Who::Everyone);
        let free = ChatSettings { edit_info: everyone, add_members: everyone, ..ChatSettings::default() };
        let free = ChatFacts { settings: free, ..group(MemberRole::Member) };
        assert!(has(&free, cap::ADMIN_NAME) && has(&free, cap::ADMIN_ADD) && has(&free, cap::ADMIN_DISAPPEARING));
        assert!(!has(&free, cap::ADMIN_REMOVE));
        let community = ChatFacts { shape: shape::COMMUNITY, ..group(MemberRole::Owner) };
        assert!(has(&community, cap::CHAT_DELETE_ALL) && has(&community, cap::ADMIN_CHILDREN));

        // What is told is what is carried out, in its own list for channels.
        for built in [BUILT, BUILT_IN_CHANNELS, BUILT_FOR_ACCOUNT] {
            assert!(built.is_sorted() && built.windows(2).all(|two| two[0] != two[1]));
        }
        assert_eq!(told_of_chat(&owner), BUILT_IN_CHANNELS);
        assert_eq!(told_of_chat(&admin).len(), BUILT.len() - 2, "all but blocking and presence");
        assert!(!told_of_chat(&person).iter().any(|c| c.starts_with("call.") || c == cap::MSG_STAR));
    }

    #[test]
    fn turning_admin_adds_the_admin_capabilities() {
        let (member, admin) = (chat_caps(&group(MemberRole::Member)), chat_caps(&group(MemberRole::Admin)));
        assert!(member.iter().all(|c| admin.contains(c)));
        let new: Vec<_> = admin.into_iter().filter(|c| !member.contains(c)).collect();
        assert_eq!(new, [
            cap::ADMIN_ADD,
            cap::ADMIN_DESCRIPTION,
            cap::ADMIN_DISAPPEARING,
            cap::ADMIN_LINK,
            cap::ADMIN_NAME,
            cap::ADMIN_PICTURE,
            cap::ADMIN_REMOVE,
            cap::ADMIN_ROLES,
            cap::ADMIN_SETTINGS,
            cap::MSG_DELETE_OTHERS,
        ]);
        // Two of them hang on a setting of the group.
        let settings = ChatSettings { approval: Some(true), admin_reports: Some(true), ..ChatSettings::default() };
        let asked = ChatFacts { settings, ..group(MemberRole::Admin) };
        assert!(has(&asked, cap::ADMIN_REQUESTS) && has(&asked, cap::ADMIN_REPORTS));
        assert!(!has(&ChatFacts { role: MemberRole::Member, ..asked }, cap::ADMIN_REQUESTS));
        // In a group where only admins write it is what lets me write.
        let quiet = announce(group(MemberRole::Member));
        assert!(!has(&quiet, cap::SEND_TEXT));
        assert!(has(&ChatFacts { role: MemberRole::Admin, ..quiet }, cap::SEND_TEXT));
    }

    #[test]
    fn call_caps_follow_the_size_of_the_group() {
        let of = |size, role| ChatFacts { size: Some(size), ..group(role) };
        for (size, can) in [(1, false), (2, true), (32, true), (33, false)] {
            let facts = of(size, MemberRole::Member);
            for name in [cap::CALL_VOICE, cap::CALL_VIDEO, cap::CALL_UPGRADE, cap::CALL_GROUP, cap::CALL_SCREEN] {
                assert_eq!(has(&facts, name), can, "{name} with {size}");
            }
        }
        assert!(!has(&announce(of(5, MemberRole::Member)), cap::CALL_VOICE));
        assert!(has(&announce(of(5, MemberRole::Admin)), cap::CALL_VOICE));
        assert!(!has(&ChatFacts { size: None, ..group(MemberRole::Member) }, cap::CALL_VOICE));
    }

    #[test]
    fn limits_per_kind() {
        let (person, posts) = (chat_limits(&direct()), chat_limits(&channel(MemberRole::Member)));
        assert_eq!(person, chat_limits(&group(MemberRole::Member)));
        assert_eq!((person.text, person.caption, person.file), (Some(65_536), Some(1024), Some(2_000_000_000)));
        assert_eq!((person.edit_window, person.delete_window), (Some(900), Some(216_000)));
        assert_eq!((person.delete_others_window, person.album), (Some(216_000), Some(100)));
        assert_eq!((person.reactions_each, person.poll_options, person.pinned_messages), (Some(1), Some(12), Some(3)));
        assert_eq!(person.pin_durations, [86_400, 604_800, 2_592_000]);
        assert_eq!(person.disappearing, [86_400, 604_800, 7_776_000]);
        assert_eq!(person.poll_parts, ["anonymous", "ends", "open"]);
        assert_eq!((person.slow_mode, person.schedule_min, person.schedule_max), (None, None, None));
        assert_eq!((posts.edit_window, posts.delete_window), (Some(2_592_000), Some(2_592_000)));
        assert!(posts.poll_parts.is_empty());
        let gates = Gates { schedule: true, ..Gates::default() };
        let later = chat_limits(&ChatFacts { gates, ..direct() });
        assert_eq!((later.schedule_min, later.schedule_max), (Some(600), Some(1_209_600)));
        assert_eq!(later.schedule_kinds, ["text"]);
        let gates = Gates { schedule_files: true, ..gates };
        let files = chat_limits(&ChatFacts { gates, ..direct() });
        assert_eq!(files.schedule_kinds, ["text", "image", "video", "gif"]);
    }

    /// What is told of a chat: why nothing can be written, and what would help.
    fn closed(facts: ChatFacts) -> Option<(String, Option<String>)> {
        standing(&facts).1.map(|c| (c.reason, c.remedy))
    }

    fn because(reason: &str, remedy: Option<&str>) -> Option<(String, Option<String>)> {
        Some((reason.into(), remedy.map(str::to_string)))
    }

    /// Every fact that closes a chat, all at once.
    fn shut(membership: Membership) -> ChatFacts {
        let facts = announce(group(MemberRole::Member));
        ChatFacts { membership, ended: true, phone_only: true, blocked: true, ..facts }
    }

    #[test]
    fn a_request_closes_before_anything_else() {
        assert_eq!(standing(&shut(Membership::Requested)).0, Membership::Requested);
        assert_eq!(closed(shut(Membership::Requested)), because("not_member", None));
    }

    #[test]
    fn a_group_i_may_join_offers_it() {
        assert_eq!(standing(&shut(Membership::Visitor)).0, Membership::Visitor);
        assert_eq!(closed(shut(Membership::Visitor)), because("not_member", Some("join")));
    }

    #[test]
    fn who_is_outside_cannot_write() {
        for membership in [Membership::Left, Membership::Removed, Membership::Member] {
            assert_eq!(standing(&shut(membership)).0, membership);
            assert_eq!(closed(shut(membership)), because("not_member", None));
        }
    }

    #[test]
    fn a_restricted_chat_is_for_the_phone() {
        let facts = ChatFacts { ended: false, ..shut(Membership::Member) };
        assert_eq!(closed(facts), because("phone_only", None));
        assert_eq!(closed(ChatFacts { phone_only: true, blocked: true, ..direct() }), because("phone_only", None));
    }

    #[test]
    fn whom_i_blocked_can_be_unblocked() {
        assert_eq!(closed(ChatFacts { blocked: true, ..direct() }), because("blocked", Some("unblock")));
    }

    #[test]
    fn only_admins_write_where_they_said_so() {
        assert_eq!(closed(announce(group(MemberRole::Member))), because("admins_only", None));
        assert_eq!(closed(announce(group(MemberRole::Admin))), None);
        assert_eq!(closed(group(MemberRole::Member)), None);
    }

    #[test]
    fn a_follower_reads_and_a_person_answers() {
        assert_eq!(closed(channel(MemberRole::Member)), because("channel", None));
        assert_eq!(closed(channel(MemberRole::Admin)), None);
        assert_eq!(closed(direct()), None);
    }
}
