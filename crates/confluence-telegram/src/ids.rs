//! The names of chats and messages outside this crate.
//!
//! Most are Telegram's own numbers. A chat may also be a thread inside another
//! one, and a message one that Telegram numbers apart: from the group that a
//! supergroup came from, or waiting for its hour. `ChatRef` and `MessageRef`
//! read and write all of them; whoever only handles the plain ones asks
//! `shared::chat_id` and `shared::message_id`, which say so about the rest.

use std::fmt;

use anyhow::{Context, Result, bail, ensure};

use crate::words;

/// Part of a chat that is shown as a chat of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Thread {
    /// Everything under this message: the one that opened a topic, or a post
    /// with its comments.
    Message(i32),
    /// One person inside the direct messages of a channel.
    Person(i64),
}

/// `-1001234`, `-1001234/77` or `-1001234/p5`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChatRef {
    pub peer: i64,
    pub thread: Option<Thread>,
}

impl ChatRef {
    pub fn parse(name: &str) -> Result<Self> {
        let (peer, thread) = match name.split_once('/') {
            Some((peer, thread)) => (peer, Some(thread)),
            None => (name, None),
        };
        // Nobody has the number 0, and no thread either.
        let number = |digits: &str| digits.parse::<i64>().ok().filter(|n| *n != 0);
        let thread = match thread.map(|t| (t, t.strip_prefix('p'))) {
            None => Ok(None),
            Some((_, Some(person))) => number(person).map(|p| Some(Thread::Person(p))).ok_or(()),
            Some((root, None)) => {
                root.parse().ok().filter(|m: &i32| *m > 0).map(|m| Some(Thread::Message(m))).ok_or(())
            }
        };
        match (number(peer), thread) {
            (Some(peer), Ok(thread)) => Ok(ChatRef { peer, thread }),
            _ => bail!(words::fill(words::NOT_A_CHAT, name)),
        }
    }

    /// The number of a chat that is no part of another one.
    pub fn whole(self) -> Result<i64> {
        ensure!(self.thread.is_none(), words::NOT_FOR_THIS_KIND);
        Ok(self.peer)
    }
}

impl From<i64> for ChatRef {
    fn from(peer: i64) -> Self {
        ChatRef { peer, thread: None }
    }
}

impl fmt::Display for ChatRef {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.thread {
            None => write!(f, "{}", self.peer),
            Some(Thread::Message(root)) => write!(f, "{}/{root}", self.peer),
            Some(Thread::Person(person)) => write!(f, "{}/p{person}", self.peer),
        }
    }
}

/// `12`, `g12` or `s12`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageRef {
    Plain(i32),
    /// From the basic group that a supergroup came from.
    Old(i32),
    /// Not delivered yet. The numbers of these overlap with the others'.
    Scheduled(i32),
}

impl MessageRef {
    pub fn parse(name: &str) -> Result<Self> {
        let (kind, digits): (fn(i32) -> MessageRef, _) = match name.as_bytes().first() {
            Some(b'g') => (MessageRef::Old, &name[1..]),
            Some(b's') => (MessageRef::Scheduled, &name[1..]),
            _ => (MessageRef::Plain, name),
        };
        digits.parse().map(kind).ok().with_context(|| words::fill(words::NOT_A_MESSAGE, name))
    }

    /// The number of an ordinary message.
    pub fn plain(self) -> Result<i32> {
        match self {
            MessageRef::Plain(id) => Ok(id),
            MessageRef::Old(_) | MessageRef::Scheduled(_) => bail!(words::NOT_FOR_THIS_KIND),
        }
    }

    /// How the side store files a message of a chat: whether it comes from the
    /// group before, and its number there.
    pub fn filed(self) -> Result<(bool, i32)> {
        match self {
            MessageRef::Plain(id) => Ok((false, id)),
            MessageRef::Old(id) => Ok((true, id)),
            MessageRef::Scheduled(_) => bail!(words::NOT_FOR_THIS_KIND),
        }
    }
}

impl From<i32> for MessageRef {
    fn from(id: i32) -> Self {
        MessageRef::Plain(id)
    }
}

impl fmt::Display for MessageRef {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            MessageRef::Plain(id) => write!(f, "{id}"),
            MessageRef::Old(id) => write!(f, "g{id}"),
            MessageRef::Scheduled(id) => write!(f, "s{id}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::{chat_id, message_id};

    #[test]
    fn chats_go_there_and_back() {
        let chat = |peer, thread| ChatRef { peer, thread };
        for (name, expected) in [
            ("5", chat(5, None)),
            ("-1001234", chat(-1001234, None)),
            ("-1001234/77", chat(-1001234, Some(Thread::Message(77)))),
            ("-1001234/p5", chat(-1001234, Some(Thread::Person(5)))),
            ("-1001234/p-1005", chat(-1001234, Some(Thread::Person(-1005)))),
        ] {
            assert_eq!(ChatRef::parse(name).unwrap(), expected);
            assert_eq!(expected.to_string(), name);
        }
        for name in ["", "0", "12/", "/12", "12/0", "12/-3", "12/p", "12/p0", "12/x", "12/3/4", "local-1", "x12"] {
            assert!(ChatRef::parse(name).is_err(), "{name}");
        }
    }

    #[test]
    fn messages_go_there_and_back() {
        for (name, expected) in
            [("12", MessageRef::Plain(12)), ("g12", MessageRef::Old(12)), ("s12", MessageRef::Scheduled(12))]
        {
            assert_eq!(MessageRef::parse(name).unwrap(), expected);
            assert_eq!(expected.to_string(), name);
        }
        for name in ["", "g", "s", "local-1", "12/", "x12", "sg12"] {
            assert!(MessageRef::parse(name).is_err(), "{name}");
        }
    }

    #[test]
    fn whoever_wants_the_plain_ones_is_told_about_the_rest() {
        assert_eq!((chat_id("-7").unwrap(), message_id("12").unwrap()), (-7, 12));
        for e in [chat_id("5/3"), chat_id("5/p3")].map(Result::unwrap_err) {
            assert_eq!(e.to_string(), "not supported for this kind of message");
        }
        for e in [message_id("g12"), message_id("s12")].map(Result::unwrap_err) {
            assert_eq!(e.to_string(), "not supported for this kind of message");
        }
        assert_eq!(chat_id("0").unwrap_err().to_string(), "not a Telegram chat: 0");
        assert_eq!(message_id("local-1").unwrap_err().to_string(), "not a Telegram message: local-1");
    }
}
