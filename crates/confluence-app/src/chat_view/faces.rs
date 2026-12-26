//! Who wrote what: how the bubbles of one person lie together, and in a group
//! the faces beside them and whose words a quote has.

use std::collections::HashMap;

use adw::prelude::*;
use gtk::gdk;
use confluence_core::model::*;

use super::{ChatView, album};
use crate::{bubbles, senders, transfers};

/// The picture files of the members of a chat, by what messages call them.
fn pictures(details: Option<&ChatDetails>) -> HashMap<&str, &str> {
    let members = details.into_iter().flat_map(|details| &details.members);
    members.filter_map(|member| Some((member.id.as_str(), member.avatar.as_deref()?))).collect()
}

/// Room above a bubble that goes on with the one before it, and above any
/// other.
const JOINED: i32 = 2;
const APART: i32 = 8;

impl ChatView {
    /// Has the bubbles that belong together look like it: how near they are,
    /// their corners, and which of them has the name and which one the time.
    pub(super) fn fix_groups(&self) {
        let st = self.state.borrow();
        let messages = st.messages();
        let runs = album::runs(&messages);
        let places = senders::places(&messages, &runs, st.marked_at());
        let always = self.manner.get().times;
        // What became of the last one of them, which is met first.
        let mut last = Delivery::default();
        for (run, place) in runs.iter().zip(places).rev() {
            let item = &st.items[run.start];
            let gap = if place.begins() { APART } else { JOINED };
            let group = item.bubble.as_ref().and_then(|bubble| bubble.group.as_ref());
            let shows = group.map(|group| {
                // One that got further is still in the bubble it had.
                group.becomes(album::worst(&messages[run.clone()]));
                if place.ends() {
                    last = group.status();
                }
                (group, bubbles::shows(place, always, group.status(), last))
            });
            let other = shows.filter(|(group, shows)| group.changes(place, *shows));
            if other.is_none() && item.row.margin_top() == gap {
                continue;
            }
            self.hold_above(&item.row);
            item.row.set_margin_top(gap);
            if let Some((group, shows)) = other {
                group.lie(place, shows);
            }
        }
    }

    /// The picture of somebody in the chat, as far as the network tells. Each
    /// file is read once while the chat is open.
    pub(super) fn picture_of(&self, sender: &str) -> Option<gdk::Texture> {
        let path = {
            let st = self.state.borrow();
            let member = st.details.as_ref()?.members.iter().find(|member| member.id == sender)?;
            member.avatar.clone()?
        };
        let mut read = self.faces.borrow_mut();
        read.entry(path).or_insert_with_key(|path| gdk::Texture::from_filename(path).ok()).clone()
    }

    /// Puts the face of who wrote beside the last of the bubbles that belong
    /// together, and beside no other.
    pub(super) fn fix_faces(&self) {
        let st = self.state.borrow();
        let messages = st.messages();
        let runs = album::runs(&messages);
        for (run, place) in runs.iter().zip(senders::places(&messages, &runs, st.marked_at())) {
            let item = &st.items[run.start];
            let Some(held) = item.bubble.as_ref().and_then(|bubble| bubble.face.as_ref()) else { continue };
            if !place.ends() {
                held.set_child(gtk::Widget::NONE);
                continue;
            }
            let picture = self.picture_of(&item.msg.sender);
            match held.child().and_downcast::<adw::Avatar>() {
                Some(face) => face.set_custom_image(picture.as_ref()),
                None => held.set_child(Some(&bubbles::face(&item.msg.sender_name, picture.as_ref()))),
            }
        }
    }

    /// Gives what is quoted the colour of who wrote it. The message itself may
    /// not be here, and who that is may turn out later: from the list of those
    /// who are in the chat, or from another message of theirs.
    pub(super) fn fix_quotes(&self) {
        let st = self.state.borrow();
        let messages = st.messages();
        for run in album::runs(&messages) {
            let quote = st.items[run.start].bubble.as_ref().and_then(|bubble| bubble.quote.as_ref());
            if let Some(quote) = quote {
                quote.is_of(self.quoted_by(&messages[run], &messages).sender.as_deref());
            }
        }
    }

    /// It is known now who is in the chat, and what they look like.
    pub(super) fn members_are(&self, details: ChatDetails) {
        {
            let mut st = self.state.borrow_mut();
            let before = st.details.replace(details);
            let super::State { items, details, .. } = &mut *st;
            let (before, now) = (pictures(before.as_ref()), pictures(details.as_ref()));
            for item in items.iter_mut().filter(|item| !item.msg.outgoing) {
                // A voice message has the face in its bubble. One that plays
                // keeps its form until it is over.
                let sender = item.msg.sender.as_str();
                let heard = matches!(&item.msg.content, Content::Media(media) if matches!(media.kind, MediaKind::Voice | MediaKind::Audio));
                let other = heard && before.get(sender) != now.get(sender);
                item.stale |= other && !self.player.holds(&transfers::key_of(&item.msg));
            }
        }
        self.draw();
    }

    /// What messages call somebody of this name, as far as they wrote here or
    /// are known to be in the chat.
    pub(super) fn sender_named(&self, name: &str) -> Option<String> {
        let st = self.state.borrow();
        let wrote = st.items.iter().map(|item| &item.msg).find(|m| !m.outgoing && m.sender_name == name);
        let there = || st.details.as_ref()?.members.iter().find(|member| !member.me && member.name == name);
        wrote.map(|m| m.sender.clone()).or_else(|| there().map(|member| member.id.clone()))
    }
}
