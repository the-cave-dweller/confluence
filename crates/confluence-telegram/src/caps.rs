//! What a chat allows, how much of it, and why nothing can be written there.
//!
//! `Look` holds what is known of a chat. The rules on it ask nobody: what only
//! the full information proves is left out until that is here, and then the
//! chat is described again.

use confluence_core::model::*;
use grammers_tl_types as tl;

use crate::config::Allowed;
use crate::info::{self, Full};
use crate::peers::{self, Kind, Peer, ban, flag, forbids, right};
use crate::shared::{Shared, check, now_ms};
use crate::{emoji, folders, mute, updates};

/// Where Telegram itself writes: login codes and notices.
pub const SERVICE_CHAT: i64 = 777_000;
/// Pictures and films that go out together.
pub const ALBUM: u32 = 10;
/// How far ahead a message may be scheduled, in seconds.
const SCHEDULE_MIN: u32 = 10;
const SCHEDULE_MAX: u32 = 365 * 24 * 3600;
/// The spans offered for messages that disappear: a day, a week, a month.
const DISAPPEARING: [u32; 3] = [86_400, 604_800, 2_678_400];

/// The capabilities that something here carries out. The rules know more: a
/// name is told once what it stands for works.
pub const BUILT: &[&str] = &[
    cap::ADMIN_ADD,
    cap::ADMIN_BAN,
    cap::ADMIN_DESCRIPTION,
    cap::ADMIN_DISAPPEARING,
    cap::ADMIN_LINK,
    cap::ADMIN_LINKS,
    cap::ADMIN_LOG,
    cap::ADMIN_MY_TAG,
    cap::ADMIN_NAME,
    cap::ADMIN_PICTURE,
    cap::ADMIN_REMOVE,
    cap::ADMIN_REQUESTS,
    cap::ADMIN_RIGHTS,
    cap::ADMIN_ROLES,
    cap::ADMIN_SETTINGS,
    cap::ADMIN_TAGS,
    cap::CHAT_ARCHIVE,
    cap::CHAT_BLOCK,
    cap::CHAT_CLEAR,
    cap::CHAT_CLEAR_ALL,
    cap::CHAT_DELETE,
    cap::CHAT_DELETE_ALL,
    cap::CHAT_DRAFT,
    cap::CHAT_FOLDER,
    cap::CHAT_LEAVE,
    cap::CHAT_MUTE,
    cap::CHAT_PIN,
    cap::CHAT_REPORT,
    cap::CHAT_UNREAD,
    cap::INFO_COMMON,
    cap::INFO_MEMBER_SEARCH,
    cap::INFO_MEMBERS,
    cap::INFO_ONLINE_COUNT,
    cap::INFO_PAGE,
    cap::INFO_PRESENCE,
    cap::INFO_SHARED,
    cap::MSG_AROUND,
    cap::MSG_DELETE_ALL,
    cap::MSG_DELETE_ME,
    cap::MSG_DELETE_OTHERS,
    cap::MSG_EDIT,
    cap::MSG_FORWARD,
    cap::MSG_FORWARD_ANON,
    cap::MSG_INFO,
    cap::MSG_PIN,
    cap::MSG_PIN_ME,
    cap::MSG_REACT,
    cap::MSG_REACT_ANY,
    cap::MSG_REPORT,
    cap::SEND_ALBUM,
    cap::SEND_AUDIO,
    cap::SEND_CUSTOM_EMOJI,
    cap::SEND_FILE,
    cap::SEND_FORMAT,
    cap::SEND_GIF,
    cap::SEND_HD,
    cap::SEND_MENTION,
    cap::SEND_PHOTO,
    cap::SEND_PREVIEW,
    cap::SEND_QUOTE,
    cap::SEND_REPLY,
    cap::SEND_REPLY_CHAT,
    cap::SEND_ROUND,
    cap::SEND_SILENT,
    cap::SEND_SPOILER,
    cap::SEND_STICKER,
    cap::SEND_TEXT,
    cap::SEND_VIDEO,
    cap::SEND_VIEW_ONCE,
    cap::SEND_VOICE,
];

/// What the account can do, whatever the chat, in the order of the alphabet.
/// Copies of packs are made while it has `room` for another one.
pub fn of_account(room: bool) -> Vec<String> {
    let all = [
        cap::FOLDERS,
        cap::FOLDERS_EDIT,
        cap::NEW_CHANNEL,
        cap::NEW_GROUP,
        cap::NEW_JOIN,
        cap::PACKS,
        cap::PACKS_ORDER,
        cap::PACKS_OWN,
        cap::SEND_TOKEN,
    ];
    all.into_iter().filter(|name| room || *name != cap::PACKS_OWN).map(String::from).collect()
}

/// What the rules go by.
pub struct Look<'a> {
    pub me: &'a Peer,
    pub peer: &'a Peer,
    pub full: Option<&'a Full>,
    pub allowed: &'a Allowed,
    /// Whether no message of it is here.
    pub empty: bool,
    /// Whether I keep this person from writing to me.
    pub blocked: bool,
    /// Whether I asked to join and wait for an admin.
    pub requested: bool,
    /// Whether I only look at it and never was a member.
    pub visiting: bool,
    /// For a topic of a forum: whether it is closed.
    pub topic_closed: bool,
    /// In milliseconds.
    pub now: Timestamp,
}

impl Look<'_> {
    fn is_me(&self) -> bool {
        self.peer.id == self.me.id
    }

    fn is_service(&self) -> bool {
        self.peer.id == SERVICE_CHAT
    }

    fn is_user(&self) -> bool {
        self.peer.kind == Kind::User
    }

    /// Somebody else, and no program.
    fn is_person(&self) -> bool {
        self.is_user() && !self.peer.bot && !self.is_me() && !self.is_service() && !self.peer.is(flag::DELETED)
    }

    /// Whether I am part of the group or channel. Always true of a person.
    fn is_in(&self) -> bool {
        !self.peer.is_out() && !forbids(self.peer.banned, ban::VIEW)
    }

    /// Whether I may do this as an admin.
    fn may(&self, right: u32) -> bool {
        self.is_in() && self.peer.may(right)
    }

    /// Whether I may, as a member or as an admin.
    fn is_open(&self, what: u32) -> bool {
        self.is_in() && !self.peer.is_kept_from(what)
    }

    /// Whether I may send this: one of `ban`.
    fn may_send(&self, what: u32) -> bool {
        match self.peer.kind {
            Kind::User => !self.peer.is(flag::DELETED) && !self.is_service(),
            Kind::Channel => self.may(right::POST),
            Kind::Group | Kind::Supergroup => self.is_open(what),
        }
    }

    fn channel(&self) -> Option<&tl::types::ChannelFull> {
        match self.full {
            Some(Full::Channel(c)) => Some(c),
            _ => None,
        }
    }

    fn user(&self) -> Option<&tl::types::UserFull> {
        match self.full {
            Some(Full::User(u)) => Some(u),
            _ => None,
        }
    }

    fn reactions(&self) -> Option<&tl::enums::ChatReactions> {
        match self.full? {
            Full::User(_) => None,
            Full::Chat(c) => c.available_reactions.as_ref(),
            Full::Channel(c) => c.available_reactions.as_ref(),
        }
    }

    /// Everything the chat allows, sorted, whether it is built or not.
    pub fn chat_caps(&self) -> Vec<&'static str> {
        use cap::*;
        let peer = self.peer;
        let (group, supergroup) = (peer.kind == Kind::Group, peer.kind == Kind::Supergroup);
        let channel = peer.kind == Kind::Channel;
        let (user, person, me) = (self.is_user(), self.is_person(), self.is_me());
        let mine = me || peer.is(flag::CREATOR);
        // The whole of a chat may go for everybody.
        let erasable = if user {
            person && self.allowed.delete_theirs
        } else {
            self.channel().is_some_and(|c| c.can_delete_channel)
        };
        let mut caps = Vec::new();
        let mut put = |when: bool, names: &[&'static str]| {
            if when {
                caps.extend_from_slice(names);
            }
        };
        put(true, &[CHAT_FOLDER, CHAT_PIN, CHAT_MUTE, CHAT_UNREAD, CHAT_DRAFT, CHAT_DELETE]);
        put(true, &[INFO_PAGE, INFO_SHARED, MSG_AROUND]);
        put(!me && !self.is_service(), &[CHAT_ARCHIVE]);
        put(!mine, &[CHAT_REPORT, MSG_REPORT]);
        let deletes = self.may(right::DELETE);
        let hidden_away = peer.username.is_none() && !peer.is(flag::FORUM);
        put(user || group || deletes || hidden_away, &[CHAT_CLEAR]);
        put(erasable, &[CHAT_CLEAR_ALL]);
        put(erasable || (group && self.is_in() && peer.is(flag::CREATOR)), &[CHAT_DELETE_ALL]);
        put(!user && self.is_in(), &[CHAT_LEAVE]);
        put(user && !me, &[CHAT_BLOCK]);

        // Sending
        let text = self.may_send(ban::PLAIN);
        let (photos, videos) = (self.may_send(ban::PHOTOS), self.may_send(ban::VIDEOS));
        let files = self.may_send(ban::FILES);
        let heard = !self.user().is_some_and(|u| u.voice_messages_forbidden);
        let any = text || photos || videos || files || self.may_send(ban::AUDIOS) || self.may_send(ban::VOICES);
        put(text, &[SEND_TEXT, SEND_MENTION, SEND_FORMAT, SEND_LOCATION, SEND_CONTACT]);
        put(any, &[SEND_REPLY, SEND_QUOTE, SEND_SILENT, SEND_SCHEDULE]);
        put(photos || videos, &[SEND_SPOILER, SEND_HD]);
        put(photos || videos || files || self.may_send(ban::AUDIOS), &[SEND_ALBUM]);
        put(photos, &[SEND_PHOTO]);
        put(videos, &[SEND_VIDEO]);
        put(files, &[SEND_FILE]);
        put(self.may_send(ban::AUDIOS), &[SEND_AUDIO]);
        put(self.may_send(ban::VOICES) && heard, &[SEND_VOICE]);
        put(self.may_send(ban::ROUND) && heard, &[SEND_ROUND]);
        put(self.may_send(ban::STICKERS), &[SEND_STICKER, SEND_DICE]);
        put(self.may_send(ban::GIFS), &[SEND_GIF]);
        put(!person && self.may_send(ban::POLLS), &[SEND_POLL, SEND_QUIZ]);
        put(text && self.me.is(flag::PREMIUM) && !channel, &[SEND_CHECKLIST]);
        put(text && (me || self.me.is(flag::PREMIUM)), &[SEND_CUSTOM_EMOJI]);
        put(person, &[SEND_VIEW_ONCE]);
        put(self.may_send(ban::LINKS), &[SEND_PREVIEW, SEND_PREVIEW_LAYOUT]);

        // Messages
        use tl::enums::ChatReactions as R;
        let reacts = user || (!matches!(self.reactions(), None | Some(R::None)) && self.is_open(ban::REACTIONS));
        put(reacts, &[MSG_REACT]);
        put(reacts && (user || matches!(self.reactions(), Some(R::All(_)))), &[MSG_REACT_ANY]);
        put(user || mine || text, &[MSG_EDIT, MSG_DELETE_ALL]);
        put(user || group, &[MSG_DELETE_ME]);
        put(if user { !me && self.allowed.delete_theirs } else { deletes }, &[MSG_DELETE_OTHERS]);
        let kept = peer.is(flag::PROTECTED) || self.user().is_some_and(|u| u.noforwards_peer_enabled);
        put(!kept, &[MSG_FORWARD, MSG_FORWARD_ANON, SEND_REPLY_CHAT]);
        let pins = match peer.kind {
            Kind::User => self.user().is_some_and(|u| u.can_pin_message),
            Kind::Channel => self.may(right::PIN) || self.may(right::EDIT),
            Kind::Group | Kind::Supergroup => self.may(right::PIN) || self.is_free(ban::PIN),
        };
        put(pins, &[MSG_PIN]);
        // With a person it may also be for me alone.
        put(pins && user && !me, &[MSG_PIN_ME]);
        let few = peer.members.is_some_and(|n| n.unsigned_abs() <= self.allowed.seen_by_members);
        put(person || ((group || supergroup) && self.is_in() && few), &[MSG_INFO]);
        put(supergroup || channel, &[MSG_LINK]);

        // Information
        let admin = self.is_in() && peer.is_admin();
        let members = sees_members(peer, self.full);
        put(!user && members, &[INFO_MEMBERS]);
        put((supergroup || channel) && members, &[INFO_MEMBER_SEARCH]);
        put(person, &[INFO_COMMON, INFO_PRESENCE]);
        put(group || supergroup, &[INFO_ONLINE_COUNT]);

        // Administration
        let changes = !user && (self.may(right::CHANGE_INFO) || (group && self.is_free(ban::CHANGE_INFO)));
        put(changes, &[ADMIN_NAME, ADMIN_DESCRIPTION, ADMIN_PICTURE, ADMIN_SETTINGS]);
        put(changes || user, &[ADMIN_DISAPPEARING]);
        // Of the chat with a person, only that nothing is passed on from it.
        put(person && self.me.is(flag::PREMIUM), &[ADMIN_SETTINGS]);
        put((group || supergroup) && self.is_open(ban::OWN_TAG), &[ADMIN_MY_TAG]);
        if !user {
            let invites = self.may(right::INVITE);
            put(invites, &[ADMIN_LINK, ADMIN_LINKS, ADMIN_REQUESTS]);
            put(invites || (!channel && self.is_free(ban::INVITE)), &[ADMIN_ADD]);
            put(self.may(right::BAN), &[ADMIN_REMOVE]);
            put(self.may(right::BAN) && !group, &[ADMIN_BAN]);
            let appoints = self.may(right::ADD_ADMINS) && (!group || peer.is(flag::CREATOR));
            put(appoints, &[ADMIN_ROLES]);
            put(appoints && !group, &[ADMIN_RIGHTS]);
            put(appoints || self.may(right::RANKS), &[ADMIN_TAGS]);
            put(peer.is(flag::FORUM) && (self.may(right::TOPICS) || self.is_free(ban::TOPICS)), &[ADMIN_TOPICS]);
            put(!group && admin, &[ADMIN_LOG]);
        }
        caps.sort_unstable();
        caps.dedup();
        caps
    }

    /// Whether this is left to every member, me included. An admin's own
    /// rights say it apart.
    fn is_free(&self, what: u32) -> bool {
        self.is_in() && !forbids(self.peer.banned, what) && !forbids(self.peer.default_banned, what)
    }

    /// What of it is told.
    pub fn told_caps(&self) -> Vec<String> {
        self.chat_caps().into_iter().filter(|name| BUILT.contains(name)).map(str::to_string).collect()
    }

    pub fn chat_limits(&self) -> ChatLimits {
        let (allowed, peer) = (self.allowed, self.peer);
        let own = match peer.kind {
            Kind::User => allowed.delete_window_private,
            Kind::Group => allowed.delete_window,
            Kind::Supergroup | Kind::Channel => None,
        };
        let some = match self.reactions() {
            Some(tl::enums::ChatReactions::Some(some)) => Some(&some.reactions),
            _ => None,
        };
        let parts = ["anonymous", "ends", "open", "explanation", "close"];
        // Votes in a channel have no names, whatever one wants.
        let parts = parts.iter().filter(|part| peer.kind != Kind::Channel || **part != "anonymous");
        let slow = self.channel().filter(|_| peer.is(flag::SLOW_MODE) && !peer.is_admin());
        let next = slow.and_then(|c| c.slowmode_next_send_date).map(|at| i64::from(at) * 1000);
        ChatLimits {
            text: Some(allowed.text),
            caption: Some(allowed.caption),
            file: Some(allowed.file),
            album: Some(ALBUM),
            edit_window: allowed.edit_window.filter(|_| !self.is_me()),
            delete_window: own,
            delete_others_window: own.filter(|_| peer.kind == Kind::User),
            reactions_each: Some(allowed.reactions_each),
            reactions: some.map(|some| some.iter().filter_map(name_of_reaction).collect()),
            poll_options: Some(allowed.poll_answers),
            disappearing: DISAPPEARING.to_vec(),
            slow_mode: slow.and_then(|c| u32::try_from(c.slowmode_seconds?).ok()).filter(|s| *s > 0),
            next_send: next.filter(|at| *at > self.now),
            schedule_min: Some(SCHEDULE_MIN),
            schedule_max: Some(SCHEDULE_MAX),
            poll_parts: parts.map(|part| part.to_string()).collect(),
            ..ChatLimits::default()
        }
    }

    /// Why nothing can be written there, and what I am to the chat.
    pub fn composer(&self) -> (Option<Closed>, Membership) {
        let closed = |reason: &str, until: Option<i32>, remedy: Option<&str>| {
            let until = until.map(|at| i64::from(at) * 1000);
            Some(Closed { reason: reason.into(), until, remedy: remedy.map(str::to_string) })
        };
        let peer = self.peer;
        if self.is_user() {
            return (self.with_user().and_then(|(reason, remedy)| closed(reason, None, remedy)), Membership::Member);
        }
        if forbids(peer.banned, ban::VIEW) || (peer.is(flag::FORBIDDEN) && peer.banned_until.is_some()) {
            return (closed("restricted", peer.banned_until, None), Membership::Banned);
        }
        if peer.is(flag::FORBIDDEN | flag::DEACTIVATED) {
            return (closed("not_member", None, None), Membership::Removed);
        }
        if peer.is(flag::LEFT) {
            let membership = match (self.requested, self.visiting || peer.is(flag::JOIN_TO_SEND)) {
                (true, _) => return (closed("not_member", None, None), Membership::Requested),
                (_, true) => Membership::Visitor,
                _ => Membership::Left,
            };
            // Nobody gets back into a private one by himself.
            let open = peer.username.is_some() || peer.is(flag::JOIN_TO_SEND);
            return (closed("not_member", None, open.then_some("join")), membership);
        }
        let closed = if peer.kind == Kind::Channel {
            if self.may(right::POST) { None } else { closed("channel", None, None) }
        } else if peer.is_admin() {
            None
        } else if forbids(peer.banned, ban::PLAIN) {
            closed("restricted", peer.banned_until, None)
        } else if forbids(peer.default_banned, ban::PLAIN) {
            closed("admins_only", None, None)
        } else {
            None
        };
        let topic = self.topic_closed && !self.may(right::TOPICS);
        let topic = topic.then(|| Closed { reason: "topic_closed".into(), ..Closed::default() });
        (closed.or(topic), Membership::Member)
    }

    /// Why nothing can be written to a person or bot, and the way out.
    fn with_user(&self) -> Option<(&'static str, Option<&'static str>)> {
        let peer = self.peer;
        // The full information knows whether it concerns me. The short one says
        // it of everybody but those who have each other as contacts, and
        // whoever has written may be written to.
        let paid = match self.user() {
            Some(u) => u.contact_require_premium,
            None => peer.is(flag::NEEDS_PREMIUM) && !peer.is(flag::MUTUAL) && self.empty,
        };
        if self.is_me() {
            None
        } else if peer.is(flag::DELETED) {
            Some(("deleted_account", None))
        } else if self.is_service() {
            Some(("channel", None))
        } else if self.blocked {
            Some(("blocked", Some("unblock")))
        } else if peer.bot && self.empty {
            Some(("bot_not_started", Some("start")))
        } else if paid && !self.me.is(flag::PREMIUM) {
            Some(("needs_plan", None))
        } else {
            None
        }
    }

    pub fn shape(&self) -> &'static str {
        if self.is_me() {
            shape::SAVED
        } else if self.is_service() || self.peer.is(flag::SUPPORT) {
            shape::SERVICE
        } else if self.peer.bot {
            shape::BOT
        } else if self.peer.is(flag::FORUM) {
            shape::FORUM
        } else {
            ""
        }
    }
}

/// Whether I get to see who is in a group or channel.
pub fn sees_members(peer: &Peer, full: Option<&Full>) -> bool {
    let is_in = !peer.is_out() && !forbids(peer.banned, ban::VIEW);
    let listed = matches!(full, Some(Full::Channel(c)) if c.can_view_participants && !c.participants_hidden);
    match peer.kind {
        Kind::User => false,
        Kind::Group => is_in,
        Kind::Supergroup => listed || (is_in && peer.is_admin()),
        Kind::Channel => is_in && peer.is_admin(),
    }
}

pub fn name_of_reaction(reaction: &tl::enums::Reaction) -> Option<String> {
    match reaction {
        tl::enums::Reaction::CustomEmoji(e) => Some(format!("emoji:{}", e.document_id)),
        tl::enums::Reaction::Emoji(_) => crate::convert::emoji(reaction),
        tl::enums::Reaction::Paid | tl::enums::Reaction::Empty => None,
    }
}

/// Writes into a chat what is known of it. Asks nobody: what is not here yet
/// stays as it is.
pub fn describe(shared: &Shared, chat: &mut Chat, peer: &Peer) {
    let now = now_ms();
    let me = shared.peer(shared.me()).unwrap_or_default();
    let peer = peer.clone().at(now / 1000);
    let kept = info::kept(shared, peer.id);
    let config = shared.config();
    let allowed = config.pick(me.is(flag::PREMIUM));
    let listed = check("reading a chat", shared.store.listed(peer.id));
    if let Some(ttl) = listed.ttl {
        chat.disappearing = Some(ttl).filter(|s| *s > 0);
    }
    if let Some((full, false)) = &kept {
        chat.disappearing = full.ttl();
        let before = updates::pinned_before(chat.pinned_message.take());
        chat.pinned_message = full.pinned().map(|id| id.to_string()).or(before);
        if let Full::User(u) = full {
            chat.blocked = u.blocked;
        }
    }
    let settings = listed.notify.as_deref().and_then(mute::read);
    let over = chat.muted && !chat.muted_here && chat.muted_until.is_some_and(|end| end <= now);
    if settings.is_some() || over {
        // Until the default of its kind is known, a chat stays what it was, but
        // not for longer than it was to be.
        let default = || Some((shared.default_mute(peer.kind).or(over.then_some(false))?, None));
        if let Some(silence) = settings.and_then(|s| mute::silence(&s, now)).or_else(default) {
            (chat.muted, chat.muted_until) = silence;
        }
    }
    chat.marked_unread = listed.marked;
    (chat.mentions, chat.unseen_reactions) = (listed.mentions, listed.reactions);
    chat.pin_order = listed.pin_order.filter(|_| chat.pinned);
    chat.draft = listed.draft;
    chat.folders = folders::holding(shared, chat, &peer);
    let state = check("reading a chat", shared.store.chat(peer.id));
    let empty = peer.bot || peer.is(flag::NEEDS_PREMIUM);
    let empty = empty && state.counted == 0 && !check("reading a chat", shared.store.has_any(peer.id));
    let look = Look {
        me: &me,
        peer: &peer,
        full: kept.as_ref().map(|(full, _)| full),
        allowed: &allowed,
        empty,
        blocked: chat.blocked,
        requested: chat.membership == Membership::Requested,
        visiting: chat.membership == Membership::Visitor,
        topic_closed: false,
        now,
    };
    chat.caps = Some(look.told_caps());
    (chat.closed, chat.membership) = look.composer();
    chat.shape = look.shape().into();
    chat.verified = peer.is(flag::VERIFIED);
    let known = chat.limits.take();
    if config.is_known() || kept.is_some() {
        let mut limits = look.chat_limits();
        if peer.kind == Kind::Supergroup && peer.is(flag::SLOW_MODE) && !peer.is_admin() {
            if kept.is_none() {
                limits.slow_mode = known.as_ref().and_then(|l| l.slow_mode);
            }
            // A send that went through or was refused may know better by now.
            limits.next_send = limits.next_send.max(known.and_then(|l| l.next_send));
        }
        let picture = |name: &String| Some((name.clone(), emoji::picture(shared, name)?));
        limits.reaction_pictures = limits.reactions.iter().flatten().filter_map(picture).collect();
        chat.limits = Some(limits);
    } else {
        // The server has not said yet what holds.
        chat.limits = known;
    }
}

/// Whether nothing may be taken out of a chat: forwarded, copied or saved.
pub fn is_protected(shared: &Shared, chat: i64) -> bool {
    let by_person = |full: &Full| matches!(full, Full::User(u) if u.noforwards_peer_enabled);
    shared.peer(chat).is_some_and(|p| p.is(flag::PROTECTED))
        || info::kept(shared, chat).is_some_and(|(full, _)| by_person(&full))
}

/// Describes every chat again, once what holds for all of them has changed.
pub fn describe_all(shared: &Shared) {
    let chats = check("reading the chats", shared.store.chats());
    // Nothing is noted of the chat with oneself while it is empty.
    let own = Some(shared.me()).filter(|me| !chats.contains(me));
    chats.into_iter().chain(own).for_each(|chat| shared.update_known_chat(chat, |_| {}));
}

/// Whether something is a chat with one person whose presence is told.
pub fn has_presence(shared: &Shared, peer: &Peer) -> bool {
    peer.kind == Kind::User && !peer.bot && peer.id != shared.me() && peer.id != SERVICE_CHAT
}

/// The members of a basic group, as far as they are told.
pub fn members(full: &tl::types::ChatFull) -> Vec<i64> {
    use tl::enums::{ChatParticipant as P, ChatParticipants as All};
    let All::Participants(all) = &full.participants else { return Vec::new() };
    let id = |p: &P| match p {
        P::Participant(p) => p.user_id,
        P::Creator(p) => p.user_id,
        P::Admin(p) => p.user_id,
    };
    all.participants.iter().map(id).collect()
}

/// The channel whose posts a group gets copies of, as far as it is known.
pub fn linked_channel(shared: &Shared, group: i64) -> Option<i64> {
    match info::kept(shared, group)?.0 {
        Full::Channel(c) => c.linked_chat_id.map(peers::channel),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::config::Config;
    use crate::tests::{channel_full, chat_full, user_full};

    const NOW: Timestamp = 1_700_000_000_000;
    const LATER: i32 = 1_700_000_600;

    fn person(id: i64) -> Peer {
        Peer { id, hash: Some(1), name: "Ana".into(), ..Peer::default() }
    }

    fn chat(kind: Kind) -> Peer {
        let id = if kind == Kind::Group { -20 } else { peers::channel(9) };
        Peer { id, kind, hash: Some(1), name: "Trip".into(), members: Some(500), ..Peer::default() }
    }

    fn channel(change: impl FnOnce(&mut tl::types::ChannelFull)) -> Full {
        let mut full = channel_full(9);
        change(&mut full);
        Full::Channel(Box::new(full))
    }

    fn user(change: impl FnOnce(&mut tl::types::UserFull)) -> Full {
        let mut full = user_full(5);
        change(&mut full);
        Full::User(Box::new(full))
    }

    fn all_reactions() -> Option<tl::enums::ChatReactions> {
        Some(tl::types::ChatReactionsAll { allow_custom: true }.into())
    }

    /// Asks the rules about a peer, for an account without a subscription.
    fn look<T>(peer: &Peer, full: Option<&Full>, ask: impl FnOnce(Look) -> T) -> T {
        look_as(&person(1), peer, full, ask)
    }

    fn look_as<T>(me: &Peer, peer: &Peer, full: Option<&Full>, ask: impl FnOnce(Look) -> T) -> T {
        let mut allowed = Config::default().pick(me.is(flag::PREMIUM));
        allowed.delete_theirs = true;
        let (empty, blocked, requested) = (false, false, false);
        let rest = (false, false);
        ask(Look {
            me,
            peer,
            full,
            allowed: &allowed,
            empty,
            blocked,
            requested,
            visiting: rest.0,
            topic_closed: rest.1,
            now: NOW,
        })
    }

    /// Compares with a list of names, whose first parts stand before a colon.
    fn assert_caps(got: Vec<&'static str>, expected: &[&str]) {
        assert!(got.is_sorted());
        let expected: BTreeSet<String> = expected
            .iter()
            .flat_map(|group| {
                let (first, rest) = group.split_once(": ").unwrap();
                rest.split(' ').map(move |name| format!("{first}.{name}"))
            })
            .collect();
        let got: BTreeSet<String> = got.into_iter().map(str::to_string).collect();
        let missing: Vec<_> = expected.difference(&got).collect();
        let extra: Vec<_> = got.difference(&expected).collect();
        assert!(missing.is_empty() && extra.is_empty(), "missing {missing:?}, extra {extra:?}");
    }

    const EVERY_KIND: &str = "send: text mention format location contact reply reply_chat quote silent schedule \
                              spoiler hd album photo video file audio voice round sticker dice gif preview \
                              preview_layout";

    #[test]
    fn caps_of_a_person() {
        let full = user(|u| u.can_pin_message = true);
        let expected = [
            "chat: archive folder pin mute unread draft delete report clear clear_all delete_all block",
            EVERY_KIND,
            "send: view_once",
            "msg: around report react react_any edit delete_all delete_me delete_others forward forward_anon pin \
             pin_me info",
            "info: page shared common presence",
            "admin: disappearing",
        ];
        assert_caps(look(&person(5), Some(&full), |l| l.chat_caps()), &expected);
        // Whoever takes no voice messages, and lets nothing be passed on.
        let full = user(|u| (u.voice_messages_forbidden, u.noforwards_peer_enabled) = (true, true));
        let caps = look(&person(5), Some(&full), |l| l.chat_caps());
        assert!(!caps.iter().any(|c| ["send.voice", "send.round", "msg.forward", "msg.pin"].contains(c)));
        // With a subscription I can keep what is said from being passed on.
        let me = Peer { flags: flag::PREMIUM, ..person(1) };
        assert!(look_as(&me, &person(5), None, |l| l.chat_caps()).contains(&cap::ADMIN_SETTINGS));
        // A deleted account is nobody to write to.
        let gone = Peer { flags: flag::DELETED, ..person(5) };
        let mut caps = look(&gone, None, |l| l.chat_caps());
        // What it said can still be answered somewhere else.
        caps.retain(|c| *c != cap::SEND_REPLY_CHAT);
        assert!(!caps.iter().any(|c| c.starts_with("send.") || *c == cap::INFO_PRESENCE || *c == cap::CHAT_CLEAR_ALL));
    }

    #[test]
    fn caps_of_a_bot() {
        let bot = Peer { bot: true, ..person(5) };
        let expected = [
            "chat: archive folder pin mute unread draft delete report clear block",
            EVERY_KIND,
            "send: poll quiz",
            "msg: around report react react_any edit delete_all delete_me delete_others forward forward_anon",
            "info: page shared",
            "admin: disappearing",
        ];
        assert_caps(look(&bot, None, |l| l.chat_caps()), &expected);
    }

    #[test]
    fn caps_of_saved_messages() {
        let me = person(1);
        let expected = [
            "chat: folder pin mute unread draft delete clear",
            EVERY_KIND,
            "send: poll quiz custom_emoji",
            "msg: around react react_any edit delete_all delete_me forward forward_anon",
            "info: page shared",
            "admin: disappearing",
        ];
        assert_caps(look(&me, None, |l| l.chat_caps()), &expected);
        // With a subscription also a list to tick off.
        let me = Peer { flags: flag::PREMIUM, ..me };
        assert!(look_as(&me, &me, None, |l| l.chat_caps()).contains(&cap::SEND_CHECKLIST));
    }

    #[test]
    fn without_the_plan_only_in_saved_messages() {
        let (me, ana) = (person(1), person(5));
        let with_plan = Peer { flags: flag::PREMIUM, ..me.clone() };
        let can = |peer: &Peer, me: &Peer| look_as(me, peer, None, |l| l.chat_caps()).contains(&cap::SEND_CUSTOM_EMOJI);
        assert!(can(&me, &me) && !can(&ana, &me));
        assert!(can(&with_plan, &with_plan) && can(&ana, &with_plan));
        // Where no text goes, neither do they.
        let silent = Peer { default_banned: Some(ban::SEND), ..chat(Kind::Supergroup) };
        assert!(!can(&silent, &with_plan));
    }

    #[test]
    fn caps_of_a_basic_group_member() {
        let group = Peer { default_banned: Some(ban::PIN | ban::CHANGE_INFO), members: Some(4), ..chat(Kind::Group) };
        let mut full = chat_full(20, &[1, 5]);
        full.available_reactions = all_reactions();
        let full = Full::Chat(Box::new(full));
        let member = [
            "chat: archive folder pin mute unread draft delete report clear leave",
            EVERY_KIND,
            "send: poll quiz",
            "msg: around report react react_any edit delete_all delete_me forward forward_anon info",
            "info: page shared members online_count",
            "admin: add my_tag",
        ];
        assert_caps(look(&group, Some(&full), |l| l.chat_caps()), &member);
        // Whoever made it may do everything a basic group has.
        let mine = Peer { flags: flag::CREATOR, ..group };
        let caps = look(&mine, Some(&full), |l| l.chat_caps());
        for name in ["chat.delete_all", "msg.delete_others", "msg.pin", "admin.name", "admin.roles", "admin.remove"] {
            assert!(caps.contains(&name), "{name}");
        }
        for name in ["chat.report", "msg.report", "admin.ban", "admin.rights", "admin.log"] {
            assert!(!caps.contains(&name), "{name}");
        }
    }

    #[test]
    fn caps_of_a_supergroup_member_with_media_banned() {
        let trip = Peer {
            banned: Some(ban::MEDIA | ban::REACTIONS),
            default_banned: Some(ban::POLLS | ban::PIN | ban::CHANGE_INFO | ban::INVITE),
            username: Some("trip".into()),
            ..chat(Kind::Supergroup)
        };
        let full = channel(|c| {
            (c.can_view_participants, c.available_reactions) = (true, all_reactions());
        });
        let expected = [
            "chat: archive folder pin mute unread draft delete report leave",
            "send: text mention format location contact reply reply_chat quote silent schedule sticker dice gif \
             preview preview_layout",
            "msg: around report edit delete_all forward forward_anon link",
            "info: page shared members member_search online_count",
            "admin: my_tag",
        ];
        assert_caps(look(&trip, Some(&full), |l| l.chat_caps()), &expected);
        // Tags may be for the admins to give.
        let tagless = Peer { default_banned: Some(ban::OWN_TAG), ..trip.clone() };
        assert!(!look(&tagless, Some(&full), |l| l.chat_caps()).contains(&cap::ADMIN_MY_TAG));
        // Who is in it may be hidden from members.
        let hidden = channel(|c| (c.can_view_participants, c.participants_hidden) = (true, true));
        assert!(!look(&trip, Some(&hidden), |l| l.chat_caps()).contains(&cap::INFO_MEMBERS));
    }

    #[test]
    fn caps_of_a_supergroup_admin() {
        let rights = right::CHANGE_INFO | right::DELETE | right::BAN | right::INVITE | right::PIN | right::TOPICS;
        let trip = Peer {
            admin: Some(rights),
            default_banned: Some(ban::SEND | ban::PIN | ban::TOPICS | ban::REACTIONS),
            flags: flag::FORUM,
            username: Some("trip".into()),
            ..chat(Kind::Supergroup)
        };
        let full = channel(|c| c.available_reactions = all_reactions());
        let expected = [
            "chat: archive folder pin mute unread draft delete report clear leave",
            EVERY_KIND,
            "send: poll quiz",
            "msg: around report react react_any edit delete_all delete_others forward forward_anon pin link",
            "info: page shared members member_search online_count",
            "admin: name description picture settings disappearing add link links requests remove ban topics log \
             my_tag",
        ];
        assert_caps(look(&trip, Some(&full), |l| l.chat_caps()), &expected);
        let all = Peer { admin: Some(rights | right::ADD_ADMINS), ..trip };
        let caps = look(&all, Some(&full), |l| l.chat_caps());
        assert!([cap::ADMIN_ROLES, cap::ADMIN_RIGHTS, cap::ADMIN_TAGS].iter().all(|c| caps.contains(c)));
    }

    #[test]
    fn caps_of_a_channel_reader() {
        let news = Peer { username: Some("news".into()), flags: flag::PROTECTED, ..chat(Kind::Channel) };
        let full = channel(|c| c.available_reactions = all_reactions());
        let expected = [
            "chat: archive folder pin mute unread draft delete report leave",
            "msg: around report react react_any link",
            "info: page shared",
        ];
        assert_caps(look(&news, Some(&full), |l| l.chat_caps()), &expected);
    }

    #[test]
    fn caps_of_a_channel_owner() {
        let mine = Peer { username: Some("news".into()), flags: flag::CREATOR, ..chat(Kind::Channel) };
        let full = channel(|c| c.can_delete_channel = true);
        let expected = [
            "chat: archive folder pin mute unread draft delete clear clear_all delete_all leave",
            EVERY_KIND,
            "send: poll quiz",
            "msg: around edit delete_all delete_others forward forward_anon pin link",
            "info: page shared members member_search",
            "admin: name description picture settings disappearing add link links requests remove ban roles rights \
             tags log",
        ];
        assert_caps(look(&mine, Some(&full), |l| l.chat_caps()), &expected);
    }

    #[test]
    fn caps_of_a_left_group() {
        let left = Peer { flags: flag::LEFT, gone: true, ..chat(Kind::Supergroup) };
        let full = channel(|c| c.available_reactions = all_reactions());
        let expected = [
            "chat: archive folder pin mute unread draft delete report clear",
            "msg: around report forward forward_anon link",
            "send: reply_chat",
            "info: page shared online_count",
        ];
        assert_caps(look(&left, Some(&full), |l| l.chat_caps()), &expected);
    }

    #[test]
    fn caps_without_full_information() {
        // Only what the short object proves.
        let news = Peer { flags: flag::CREATOR, ..chat(Kind::Channel) };
        let trip = chat(Kind::Supergroup);
        let of = |peer: &Peer| look(peer, None, |l| l.chat_caps());
        assert!(!of(&news).contains(&cap::CHAT_CLEAR_ALL) && !of(&news).contains(&cap::CHAT_DELETE_ALL));
        assert!(!of(&person(5)).contains(&cap::MSG_PIN));
        for name in [cap::INFO_MEMBERS, cap::MSG_REACT, cap::MSG_REACT_ANY] {
            assert!(!of(&trip).contains(&name), "{name}");
        }
        assert!(of(&trip).contains(&cap::SEND_TEXT) && of(&person(5)).contains(&cap::MSG_REACT));
    }

    #[test]
    fn only_what_is_built_is_told() {
        let told = look(&person(5), None, |l| l.told_caps());
        let expected = [
            "admin.disappearing",
            "chat.archive",
            "chat.block",
            "chat.clear",
            "chat.clear_all",
            "chat.delete",
            "chat.delete_all",
            "chat.draft",
            "chat.folder",
            "chat.mute",
            "chat.pin",
            "chat.report",
            "chat.unread",
            "info.common",
            "info.page",
            "info.presence",
            "info.shared",
            "msg.around",
            "msg.delete_all",
            "msg.delete_me",
            "msg.delete_others",
            "msg.edit",
            "msg.forward",
            "msg.forward_anon",
            "msg.info",
            "msg.react",
            "msg.react_any",
            "msg.report",
            "send.album",
            "send.audio",
            "send.file",
            "send.format",
            "send.gif",
            "send.hd",
            "send.mention",
            "send.photo",
            "send.preview",
            "send.quote",
            "send.reply",
            "send.reply_chat",
            "send.round",
            "send.silent",
            "send.spoiler",
            "send.sticker",
            "send.text",
            "send.video",
            "send.view_once",
            "send.voice",
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn account_caps_are_sorted_and_have_no_calls() {
        let caps = of_account(true);
        assert!(caps.is_sorted() && !caps.is_empty());
        assert!(!caps.iter().any(|c| c.starts_with("call.")));
    }

    #[test]
    fn every_name_is_a_constant_of_cap() {
        let model = include_str!("../../confluence-core/src/model.rs");
        let names = model.split("pub mod cap {").nth(1).unwrap().split("\n}\n").next().unwrap();
        let is_one = |name: &str| names.contains(&format!("&str = \"{name}\";"));
        assert!(is_one("send.text") && !is_one("send.nothing"));
        assert!(BUILT.is_sorted() && BUILT.iter().all(|name| is_one(name)));
        assert!(of_account(true).iter().all(|name| is_one(name)));
        // Every rule there is, between all of these.
        let owner = |kind| Peer { flags: flag::CREATOR | flag::FORUM, ..chat(kind) };
        let full = channel(|c| (c.can_delete_channel, c.available_reactions) = (true, all_reactions()));
        let everybody = [
            person(1),
            person(5),
            Peer { bot: true, ..person(5) },
            owner(Kind::Group),
            owner(Kind::Supergroup),
            owner(Kind::Channel),
        ];
        let mut said = BTreeSet::new();
        for peer in &everybody {
            said.extend(look(peer, Some(&full), |l| l.chat_caps()));
        }
        said.extend(look(&person(5), Some(&user(|u| u.can_pin_message = true)), |l| l.chat_caps()));
        assert!(said.iter().all(|name| is_one(name)), "{said:?}");
        assert!(BUILT.iter().all(|name| said.contains(name)));
        assert!(!said.iter().any(|name| name.starts_with("call.")));
    }

    // Limits

    #[test]
    fn no_end_is_none() {
        let of = |kind| look(&chat(kind), None, |l| l.chat_limits());
        assert_eq!((of(Kind::Group).delete_window, of(Kind::Supergroup).delete_window), (Some(172_800), None));
        let with = |peer: &Peer| look(peer, None, |l| l.chat_limits());
        let ana = with(&person(5));
        assert_eq!((ana.delete_window, ana.delete_others_window), (Some(172_800), Some(172_800)));
        assert_eq!(of(Kind::Group).delete_others_window, None);
        let mut allowed = Config::default().pick(false);
        allowed.delete_window_private = None;
        let (me, ana) = (person(1), person(5));
        let look = Look {
            me: &me,
            peer: &ana,
            full: None,
            allowed: &allowed,
            empty: false,
            blocked: false,
            requested: false,
            visiting: false,
            topic_closed: false,
            now: NOW,
        };
        assert_eq!((look.chat_limits().delete_window, look.chat_limits().delete_others_window), (None, None));
    }

    #[test]
    fn a_chat_takes_what_the_server_allows() {
        let limits = look(&person(5), None, |l| l.chat_limits());
        let expected = ChatLimits {
            text: Some(4096),
            caption: Some(1024),
            file: Some(2000 << 20),
            album: Some(10),
            edit_window: Some(172_800),
            delete_window: Some(172_800),
            delete_others_window: Some(172_800),
            reactions_each: Some(1),
            poll_options: Some(12),
            disappearing: vec![86_400, 604_800, 2_678_400],
            schedule_min: Some(10),
            schedule_max: Some(31_536_000),
            poll_parts: ["anonymous", "ends", "open", "explanation", "close"].map(str::to_string).to_vec(),
            ..ChatLimits::default()
        };
        assert_eq!(limits, expected);
        let me = Peer { flags: flag::PREMIUM, ..person(1) };
        let more = look_as(&me, &person(5), None, |l| l.chat_limits());
        assert_eq!((more.text, more.caption, more.reactions_each), (Some(8192), Some(2048), Some(3)));
    }

    #[test]
    fn slow_mode_does_not_apply_to_admins() {
        let full = channel(|c| (c.slowmode_seconds, c.slowmode_next_send_date) = (Some(30), Some(LATER)));
        let slow = Peer { flags: flag::SLOW_MODE, ..chat(Kind::Supergroup) };
        let of = |peer: &Peer| look(peer, Some(&full), |l| (l.chat_limits().slow_mode, l.chat_limits().next_send));
        assert_eq!(of(&slow), (Some(30), Some(i64::from(LATER) * 1000)));
        assert_eq!(of(&Peer { admin: Some(0), ..slow.clone() }), (None, None));
        assert_eq!(of(&Peer { flags: flag::SLOW_MODE | flag::CREATOR, ..slow.clone() }), (None, None));
        // Switched off since the full information came.
        assert_eq!(of(&Peer { flags: 0, ..slow.clone() }), (None, None));
        // A time that has passed holds nobody up.
        let full = channel(|c| (c.slowmode_seconds, c.slowmode_next_send_date) = (Some(30), Some(1)));
        assert_eq!(look(&slow, Some(&full), |l| l.chat_limits().next_send), None);
    }

    #[test]
    fn saved_messages_have_no_edit_window() {
        assert_eq!(look(&person(1), None, |l| l.chat_limits().edit_window), None);
        assert_eq!(look(&person(5), None, |l| l.chat_limits().edit_window), Some(172_800));
    }

    #[test]
    fn only_some_reactions() {
        let heart = tl::types::ReactionEmoji { emoticon: "❤".into() }.into();
        let own = tl::types::ReactionCustomEmoji { document_id: 77 }.into();
        let some = tl::types::ChatReactionsSome { reactions: vec![heart, own] }.into();
        let full = channel(|c| c.available_reactions = Some(some));
        let trip = chat(Kind::Supergroup);
        let some = look(&trip, Some(&full), |l| l.chat_limits().reactions);
        // By the names that come back when one is chosen.
        assert_eq!(some.unwrap(), ["❤\u{fe0f}", "emoji:77"]);
        let caps = look(&trip, Some(&full), |l| l.chat_caps());
        assert!(caps.contains(&cap::MSG_REACT) && !caps.contains(&cap::MSG_REACT_ANY));
        let custom = crate::convert::reaction("emoji:77");
        assert_eq!(custom, [tl::types::ReactionCustomEmoji { document_id: 77 }.into()]);

        let all = channel(|c| c.available_reactions = all_reactions());
        assert_eq!(look(&trip, Some(&all), |l| l.chat_limits().reactions), None);
        let none = channel(|c| c.available_reactions = Some(tl::enums::ChatReactions::None));
        assert!(!look(&trip, Some(&none), |l| l.chat_caps()).contains(&cap::MSG_REACT));
    }

    #[test]
    fn a_channel_poll_has_no_choice_of_names() {
        let parts = |kind| look(&chat(kind), None, |l| l.chat_limits().poll_parts);
        assert_eq!(parts(Kind::Channel), ["ends", "open", "explanation", "close"]);
        assert_eq!(parts(Kind::Supergroup).first().map(String::as_str), Some("anonymous"));
    }

    // Why nothing can be written

    type Why = (Option<(String, Option<Timestamp>, Option<String>)>, Membership);

    fn why(look: Look) -> Why {
        let (closed, membership) = look.composer();
        (closed.map(|c| (c.reason, c.until, c.remedy)), membership)
    }

    fn closed(reason: &str, until: Option<i32>, remedy: Option<&str>, membership: Membership) -> Why {
        let until = until.map(|at| i64::from(at) * 1000);
        (Some((reason.into(), until, remedy.map(str::to_string))), membership)
    }

    const OPEN: Why = (None, Membership::Member);

    #[test]
    fn a_deleted_account_gets_nothing() {
        let gone = Peer { flags: flag::DELETED, ..person(5) };
        assert_eq!(look(&gone, None, why), closed("deleted_account", None, None, Membership::Member));
        assert_eq!(look(&person(5), None, why), OPEN);
    }

    #[test]
    fn a_blocked_person_can_be_let_in_again() {
        let answer = look(&person(5), None, |l| why(Look { blocked: true, ..l }));
        assert_eq!(answer, closed("blocked", None, Some("unblock"), Membership::Member));
    }

    #[test]
    fn a_bot_has_to_be_started() {
        let bot = Peer { bot: true, ..person(5) };
        let answer = look(&bot, None, |l| why(Look { empty: true, ..l }));
        assert_eq!(answer, closed("bot_not_started", None, Some("start"), Membership::Member));
        // One that keeps away from groups is written to all the same.
        assert_eq!(look(&Peer { flags: flag::NO_GROUPS, ..bot }, None, why), OPEN);
    }

    #[test]
    fn some_people_take_messages_from_subscribers_only() {
        let ana = Peer { flags: flag::NEEDS_PREMIUM, ..person(5) };
        let needs_plan = closed("needs_plan", None, None, Membership::Member);
        assert_eq!(look(&ana, None, |l| why(Look { empty: true, ..l })), needs_plan);
        assert_eq!(look(&ana, Some(&user(|u| u.contact_require_premium = true)), why), needs_plan);
        let me = Peer { flags: flag::PREMIUM, ..person(1) };
        assert_eq!(look_as(&me, &ana, None, |l| why(Look { empty: true, ..l })), OPEN);
        // Whoever has written gets an answer, and the full information knows.
        assert_eq!(look(&ana, None, why), OPEN);
        assert_eq!(look(&ana, Some(&user(|_| {})), |l| why(Look { empty: true, ..l })), OPEN);
    }

    #[test]
    fn telegram_itself_takes_no_answers() {
        assert_eq!(look(&person(SERVICE_CHAT), None, why), closed("channel", None, None, Membership::Member));
    }

    #[test]
    fn readers_of_a_channel_do_not_post() {
        let news = chat(Kind::Channel);
        assert_eq!(look(&news, None, why), closed("channel", None, None, Membership::Member));
        let editor = Peer { admin: Some(right::EDIT), ..news.clone() };
        assert_eq!(look(&editor, None, why), closed("channel", None, None, Membership::Member));
        assert_eq!(look(&Peer { admin: Some(right::POST), ..news }, None, why), OPEN);
    }

    #[test]
    fn a_public_group_can_be_joined() {
        let left = Peer { flags: flag::LEFT, username: Some("trip".into()), ..chat(Kind::Supergroup) };
        assert_eq!(look(&left, None, why), closed("not_member", None, Some("join"), Membership::Left));
        let answer = look(&left, None, |l| why(Look { visiting: true, ..l }));
        assert_eq!(answer, closed("not_member", None, Some("join"), Membership::Visitor));
        // Nobody gets back into a private one by himself.
        let private = Peer { username: None, ..left };
        assert_eq!(look(&private, None, why), closed("not_member", None, None, Membership::Left));
    }

    #[test]
    fn whoever_was_removed_is_no_member() {
        for peer in [
            Peer { flags: flag::FORBIDDEN, ..chat(Kind::Group) },
            Peer { flags: flag::FORBIDDEN, gone: true, ..chat(Kind::Supergroup) },
            Peer { flags: flag::DEACTIVATED, ..chat(Kind::Group) },
        ] {
            assert_eq!(look(&peer, None, why), closed("not_member", None, None, Membership::Removed));
        }
    }

    #[test]
    fn a_ban_tells_when_it_ends() {
        let banned = Peer { flags: flag::FORBIDDEN, banned_until: Some(LATER), ..chat(Kind::Supergroup) };
        assert_eq!(look(&banned, None, why), closed("restricted", Some(LATER), None, Membership::Banned));
        let unseen = Peer { banned: Some(ban::VIEW), ..chat(Kind::Supergroup) };
        assert_eq!(look(&unseen, None, why), closed("restricted", None, None, Membership::Banned));
    }

    #[test]
    fn a_restricted_member_reads_on() {
        for what in [ban::PLAIN, ban::SEND] {
            let quiet = Peer { banned: Some(what), banned_until: Some(LATER), ..chat(Kind::Supergroup) };
            assert_eq!(look(&quiet, None, why), closed("restricted", Some(LATER), None, Membership::Member));
            let for_ever = Peer { banned_until: None, ..quiet };
            assert_eq!(look(&for_ever, None, why), closed("restricted", None, None, Membership::Member));
        }
        let no_pictures = Peer { banned: Some(ban::MEDIA), ..chat(Kind::Supergroup) };
        assert_eq!(look(&no_pictures, None, why), OPEN);
    }

    #[test]
    fn where_only_admins_write() {
        for kind in [Kind::Group, Kind::Supergroup] {
            let quiet = Peer { default_banned: Some(ban::SEND), ..chat(kind) };
            assert_eq!(look(&quiet, None, why), closed("admins_only", None, None, Membership::Member));
            assert_eq!(look(&Peer { admin: Some(0), ..quiet }, None, why), OPEN);
        }
    }

    #[test]
    fn a_discussion_wants_to_be_joined_first() {
        let talk = Peer { flags: flag::LEFT | flag::JOIN_TO_SEND, ..chat(Kind::Supergroup) };
        assert_eq!(look(&talk, None, why), closed("not_member", None, Some("join"), Membership::Visitor));
    }

    #[test]
    fn a_request_to_join_waits() {
        let left = Peer { flags: flag::LEFT | flag::JOIN_REQUEST, ..chat(Kind::Supergroup) };
        let answer = look(&left, None, |l| why(Look { requested: true, ..l }));
        assert_eq!(answer, closed("not_member", None, None, Membership::Requested));
    }

    #[test]
    fn a_closed_topic_is_open_to_who_keeps_it() {
        let forum = Peer { flags: flag::FORUM, ..chat(Kind::Supergroup) };
        let ask = |peer: &Peer| look(peer, None, |l| why(Look { topic_closed: true, ..l }));
        assert_eq!(ask(&forum), closed("topic_closed", None, None, Membership::Member));
        assert_eq!(ask(&Peer { admin: Some(right::TOPICS), ..forum }), OPEN);
    }

    #[test]
    fn every_chat_has_its_shape() {
        let shape = |peer: &Peer| look(peer, None, |l| l.shape());
        assert_eq!((shape(&person(1)), shape(&person(5)), shape(&person(SERVICE_CHAT))), ("saved", "", "service"));
        assert_eq!(shape(&Peer { flags: flag::SUPPORT, ..person(5) }), "service");
        assert_eq!(shape(&Peer { bot: true, ..person(5) }), "bot");
        assert_eq!(shape(&Peer { flags: flag::FORUM, ..chat(Kind::Supergroup) }), "forum");
        assert_eq!(shape(&chat(Kind::Supergroup)), "");
    }
}
