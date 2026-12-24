//! Chat and user identifiers.
//!
//! WhatsApp addresses the same person by phone number (`…@s.whatsapp.net`) or
//! by an opaque id (`…@lid`). Confluence files everything under the phone number
//! as soon as the pair is known.

use anyhow::{Context, Result};
use confluence_core::model::ChatKind;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore_binary::JidExt;

use crate::store::Entry;

/// The device-less address of a person or chat, as text.
pub fn bare(jid: &Jid) -> String {
    jid.to_user_jid().to_non_ad_string()
}

/// Parses a stored address; `None` for anything that is not one.
pub fn parse(id: &str) -> Option<Jid> {
    id.parse::<Jid>().ok().filter(|j| !j.user.is_empty())
}

/// Orders two addresses of one person as (lid, phone number), when they are
/// one of each.
pub fn lid_pair(a: &Jid, b: &Jid) -> Option<(String, String)> {
    let (lid, pn) = match (a.server.is_lid_family(), b.server.is_pn_family()) {
        (true, true) => (a, b),
        _ if a.server.is_pn_family() && b.server.is_lid_family() => (b, a),
        _ => return None,
    };
    Some((bare(lid), bare(pn)))
}

pub fn kind(id: &str) -> ChatKind {
    match parse(id) {
        Some(j) if j.is_group() => ChatKind::Group,
        Some(j) if j.is_newsletter() => ChatKind::Channel,
        _ => ChatKind::Direct,
    }
}

/// Whether the address names a conversation the chat list should show. Status
/// posts, broadcast lists and server accounts are not.
pub fn is_chat(jid: &Jid) -> bool {
    jid.is_group()
        || jid.is_newsletter()
        || (jid.server.is_pn_family() && jid.user != "0" && jid.user != "server")
        || jid.server.is_lid_family()
        || jid.is_bot()
}

/// A stored message as the network knows it: with the addresses it had on the
/// wire.
pub struct Target {
    chat: Jid,
    sender: Option<Jid>,
    id: MessageId,
    from_me: bool,
}

impl Target {
    pub fn of(entry: &Entry) -> Result<Self> {
        Ok(Target {
            chat: parse(&entry.wire_chat).context("not a WhatsApp chat")?,
            sender: parse(&entry.sender),
            id: MessageId::new(&entry.id)?,
            from_me: entry.from_me,
        })
    }

    pub fn reference(&self) -> Result<MessageRef<'_>> {
        Ok(MessageRef::new(&self.chat, self.id.clone(), self.sender.as_ref(), self.from_me)?)
    }

    /// The same for a list of messages, where an own one names nobody.
    pub fn listed(&self) -> Result<MessageRef<'_>> {
        let sender = self.sender.as_ref().filter(|_| !self.from_me);
        Ok(MessageRef::new(&self.chat, self.id.clone(), sender, self.from_me)?)
    }
}

/// What to call someone whose name is unknown.
pub fn fallback_name(id: &str) -> String {
    match parse(id) {
        Some(j) if j.server.is_pn_family() => format!("+{}", j.user_base()),
        Some(j) if j.is_group() => "Group".into(),
        Some(j) if j.is_newsletter() => "Channel".into(),
        Some(j) if j.server.is_lid_family() => {
            // The hidden id means nothing to anyone; a short tail tells two
            // unknown people of a group apart.
            let user = j.user_base();
            let tail: String = user.chars().skip(user.chars().count().saturating_sub(4)).collect();
            format!("~{tail}")
        }
        _ => id.to_string(),
    }
}

/// The phone number of somebody whose address does not hide it.
pub fn number(id: &str) -> Option<String> {
    parse(id).filter(|j| j.server.is_pn_family()).map(|_| fallback_name(id))
}

/// Digits WhatsApp accepts as a phone number, from whatever the user typed.
pub fn phone_digits(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0').to_string();
    (7..=15).contains(&digits.len()).then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j(s: &str) -> Jid {
        s.parse().unwrap()
    }

    #[test]
    fn strips_devices() {
        assert_eq!(bare(&j("34600111222:7@s.whatsapp.net")), "34600111222@s.whatsapp.net");
        assert_eq!(bare(&j("99887766:3@lid")), "99887766@lid");
        assert_eq!(bare(&j("1203630@g.us")), "1203630@g.us");
    }

    #[test]
    fn pairs_either_way_round() {
        let (pn, lid) = (j("34600111222:7@s.whatsapp.net"), j("99887766@lid"));
        let want = Some(("99887766@lid".to_string(), "34600111222@s.whatsapp.net".to_string()));
        assert_eq!(lid_pair(&pn, &lid), want);
        assert_eq!(lid_pair(&lid, &pn), want);
        assert_eq!(lid_pair(&lid, &lid), None);
        assert_eq!(lid_pair(&pn, &j("1203630@g.us")), None);
    }

    #[test]
    fn kinds_and_filter() {
        assert_eq!(kind("1203630@g.us"), ChatKind::Group);
        assert_eq!(kind("1203630@newsletter"), ChatKind::Channel);
        assert_eq!(kind("34600111222@s.whatsapp.net"), ChatKind::Direct);
        assert!(!is_chat(&j("status@broadcast")));
        assert!(!is_chat(&j("0@s.whatsapp.net")));
        assert!(is_chat(&j("99887766@lid")));
    }

    #[test]
    fn names_for_strangers() {
        assert_eq!(fallback_name("34600111222@s.whatsapp.net"), "+34600111222");
        assert_eq!(fallback_name("99887766@lid"), "~7766");
    }

    #[test]
    fn phone_input() {
        assert_eq!(phone_digits("+34 600-111-222").as_deref(), Some("34600111222"));
        assert_eq!(phone_digits("0034600111222").as_deref(), Some("34600111222"));
        assert_eq!(phone_digits("12"), None);
    }
}
