//! Changing what was said: editing, deleting and reacting, within what the
//! network of a chat takes.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use confluence_core::backend::Refused;
use confluence_core::model::{Content, MediaKind, TextEntity, Timestamp};
use matrix_sdk::Room;
use matrix_sdk::media::{MediaFormat, MediaThumbnailSettings};
use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;
use matrix_sdk::ruma::{EventId, OwnedMxcUri, TransactionId, UInt};
use serde_json::{Value, json};

use crate::backend::{Session, event_id};
use crate::compose::Prepared;
use crate::links::ReactionRow;
use crate::mapping::{self, Mapped};
use crate::sync::now;
use crate::timeline::{ADDRESS, Batch, CUSTOM, Wanted, reaction_picture, words};
use crate::{errors, format, media, raw, say};

/// Answered messages looked up for one page of a chat.
const QUOTES: usize = 20;
/// Pictures of emoji fetched for the texts of a chat that is opened.
const TEXT_EMOJI: usize = 100;
/// Side of the picture of a reaction, in pixels.
const REACTION_SIZE: u32 = 96;

/// Whether something is older than the seconds a network gives for it.
fn too_late(ts: Timestamp, limit: Option<u32>) -> bool {
    limit.is_some_and(|seconds| now().saturating_sub(ts) > Timestamp::from(seconds) * 1000)
}

/// An emoji without the character that asks for its coloured form.
fn bare(emoji: &str) -> String {
    emoji.replace('\u{fe0f}', "")
}

/// The new text of a message, of the kind the message was sent as. Nothing for
/// what is only shown as text, such as a place, an emote or a poll: the edit
/// would turn it into plain text for everybody.
fn replacement_text(original: &Value, new: &Prepared) -> Option<RoomMessageEventContentWithoutRelation> {
    use RoomMessageEventContentWithoutRelation as Text;
    if original["type"] != "m.room.message" {
        return None;
    }
    let text = match (original["content"]["msgtype"].as_str()?, &new.html) {
        ("m.text", _) => new.text(),
        ("m.notice", None) => Text::notice_plain(&new.body),
        ("m.notice", Some(html)) => Text::notice_html(&new.body, html),
        _ => return None,
    };
    Some(match &new.mentions {
        Some(mentions) => text.add_mentions(mentions.clone()),
        None => text,
    })
}

impl Session {
    /// Hands the changes of a batch over and sees to what they lack. Returns
    /// how many messages are new.
    pub fn settle(self: &Arc<Self>, room: &Room, mut batch: Batch<'_>, history: bool) -> usize {
        self.take_back(room, batch.take_unwanted());
        let wanted = batch.take_wanted();
        let added = batch.finish(history);
        self.fetch_wanted(room, wanted);
        added
    }

    fn fetch_wanted(self: &Arc<Self>, room: &Room, wanted: Wanted) {
        for id in wanted.originals {
            self.reread(room, id);
        }
        for address in wanted.pictures {
            self.fetch_emoji(address);
        }
        let chat = self.chat_of(room);
        for (call, until) in wanted.rings {
            self.watch_ring(chat.clone(), call, until);
        }
        if self.is_watched(&chat) {
            wanted.emoji.into_iter().for_each(|address| self.fetch_emoji(address));
        }
        // An old conversation is full of answers to older messages, so only
        // those of the chat that is being looked at are worth a request.
        if self.is_watched(&chat) && !wanted.quotes.is_empty() {
            let (session, room) = (self.clone(), room.clone());
            self.spawn(async move {
                for (id, target) in wanted.quotes.into_iter().rev().take(QUOTES) {
                    session.fetch_quote(&room, &chat, &id, &target).await;
                }
            });
        }
    }

    /// Reads a message again as the server has it.
    pub fn reread(self: &Arc<Self>, room: &Room, id: String) {
        let Ok(id) = EventId::parse(id) else { return };
        let (session, room) = (self.clone(), room.clone());
        self.spawn(async move {
            match room.event(&id, None).await {
                Ok(event) => {
                    session.ingest_history(&room, &[event]).await;
                }
                Err(e) => log::warn!("[matrix] {id} could not be read again: {e}"),
            }
        });
    }

    /// Fetches the pictures that the texts of a chat lack.
    pub fn fetch_text_emoji(self: &Arc<Self>, chat: &str) {
        for address in self.links.emoji_wanted(chat, TEXT_EMOJI) {
            self.fetch_emoji(address);
        }
    }

    /// Fetches the picture of an emoji, for reactions and texts.
    fn fetch_emoji(self: &Arc<Self>, address: String) {
        if !self.first_attempt(&address) {
            return;
        }
        let session = self.clone();
        self.spawn(async move {
            let Ok(_permit) = session.downloads.acquire().await else { return };
            let path = reaction_picture(&*session.host, &session.account, &address);
            let source = || MediaSource::Plain(OwnedMxcUri::from(address.as_str()));
            let size = UInt::from(REACTION_SIZE);
            let small = MediaFormat::Thumbnail(MediaThumbnailSettings::new(size, size));
            let mut result = media::download(&session.client, source(), small, &path, |_, _| ()).await;
            if result.is_err() {
                // Some servers cannot scale the images of bridged networks.
                result = media::download(&session.client, source(), MediaFormat::File, &path, |_, _| ()).await;
            }
            if let Err(e) = result {
                log::debug!("[matrix] picture of an emoji: {e:#}");
                return;
            }
            for (chat, message) in session.links.reacted_with(&address) {
                let mut batch = session.batch(&chat);
                batch.refresh_reactions(&message);
                batch.finish(false);
            }
            for (chat, message) in session.links.take_emoji_uses(&address) {
                let mut batch = session.batch(&chat);
                batch.refresh_emoji(&message);
                batch.finish(false);
            }
        });
    }

    /// Completes an answer with the message it answers.
    async fn fetch_quote(self: &Arc<Self>, room: &Room, chat: &str, id: &str, target: &str) {
        if !self.first_attempt(&format!("{id} {target}")) {
            return;
        }
        let Ok(target) = EventId::parse(target) else { return };
        let event = match room.load_or_fetch_event(&target, None).await {
            Ok(event) if event.kind.is_utd() => return,
            Ok(event) => crate::sync::json(&event),
            Err(e) => return log::debug!("[matrix] the message that {id} answers: {e}"),
        };
        let names = self.names(room, mapping::mentioned_users(&event)).await;
        let bridge = self.bridge(room).await;
        let context = self.context(chat, false, &bridge, &names);
        let Mapped::Message { message, .. } = mapping::map_event(&context, &event, None) else { return };
        if let Some(mut answer) = self.host.get_message(&self.account, chat, id) {
            answer.reply = Some(crate::timeline::preview(&message));
            self.host.upsert_message(answer, false);
        }
    }

    /// Changes the text of a message of the account, or what stands under its
    /// file. Without `entities`, the formatting stays on the words that do.
    pub async fn edit(
        self: &Arc<Self>,
        chat: &str,
        message: &str,
        body: &str,
        entities: Option<&[TextEntity]>,
    ) -> Result<()> {
        let room = self.room(chat)?;
        let stored = self.host.get_message(&self.account, chat, message).context("unknown message")?;
        if !stored.outgoing {
            return Err(Refused(say::NOT_OWN.into()).into());
        }
        let caption = match &stored.content {
            Content::Text { .. } => None,
            Content::Media(media) if media.kind != MediaKind::Sticker => Some(media.kind),
            _ => bail!(say::NOT_TEXT),
        };
        let entities = match entities {
            Some(entities) => entities.to_vec(),
            None => format::carried(words(&stored.content), &stored.entities, body),
        };
        let features = self.bridge(&room).await.features;
        let new = self.prepared(&room, features.as_deref(), body, &entities).await;
        let body = new.body.as_str();
        if let Some(features) = features {
            let edits = self.links.edits_of(chat, message, self.me.as_str()).len();
            let most = features.edit_max_count as usize;
            if too_late(stored.ts, features.edit_max_age) || (most > 0 && edits >= most) {
                return Err(Refused(say::TOO_LATE_TO_EDIT.into()).into());
            }
            let longest = match caption {
                Some(kind) => features.file.get(media::kind_name(kind)).map_or(0, |file| file.max_caption_length),
                None => features.max_text_length,
            };
            if longest > 0 && body.chars().count() > longest as usize {
                return Err(Refused(say::TOO_LONG.into()).into());
            }
        }

        let target = event_id(message)?;
        let (edited, shown) = match stored.content {
            Content::Media(media) => {
                let caption = Some(body.to_string()).filter(|body| !body.trim().is_empty());
                let (formatted_caption, mentions) = (new.formatted(), new.mentions.clone());
                let edited = EditedContent::MediaCaption { caption: caption.clone(), formatted_caption, mentions };
                (edited, Content::Media(confluence_core::model::Media { caption, ..media }))
            }
            _ => {
                let original = room.load_or_fetch_event(&target, None).await;
                let original = original.map_err(errors::refused).context(say::NOT_EDITED)?;
                if original.kind.is_utd() {
                    bail!(say::NOT_EDITED);
                }
                let original: Value = original.raw().deserialize_as_unchecked()?;
                let text = replacement_text(&original, &new).context(say::NOT_TEXT)?;
                (EditedContent::RoomMessage(text), Content::Text { body: body.to_string() })
            }
        };
        let edit = room.make_edit_event(&target, edited).await;
        let edit = edit.map_err(errors::edit_refused).context(say::NOT_EDITED)?;
        room.send(edit).await.map_err(errors::refused).context(say::NOT_EDITED)?;
        let mut batch = self.batch(chat);
        batch.show_edit(message, shown, new.entities);
        self.settle(&room, batch, false);
        Ok(())
    }

    /// Deletes a message for everybody.
    pub async fn delete(self: &Arc<Self>, chat: &str, message: &str) -> Result<()> {
        let room = self.room(chat)?;
        let id = event_id(message)?;
        let features = self.bridge(&room).await.features;
        let stored = self.host.get_message(&self.account, chat, message);
        if let (Some(features), Some(stored)) = (&features, stored)
            && too_late(stored.ts, features.delete_max_age)
        {
            return Err(Refused(say::TOO_LATE_TO_DELETE.into()).into());
        }
        let hidden = features.is_some_and(|features| features.delete_hide_placeholder);
        let own = if hidden {
            // The request of the library has no room for the mark.
            let token = TransactionId::new();
            let room = room.room_id().as_str();
            let path = ["_matrix", "client", "v3", "rooms", room, "redact", message, token.as_str()];
            let answer = raw::put(&self.client, &path, &json!({mapping::NO_PLACEHOLDER: true})).await;
            let answer = answer.map_err(raw::Failed::refused).context(say::NOT_DELETED)?;
            answer["event_id"].as_str().map(str::to_string)
        } else {
            let redacted = room.redact(&id, None, None).await;
            let redacted = redacted.map_err(|e| errors::refused(e.into())).context(say::NOT_DELETED)?;
            Some(redacted.event_id.to_string())
        };
        let mut batch = self.batch(chat);
        batch.apply(Mapped::Redaction { target: message.to_string(), own, hidden }, None, false);
        self.settle(&room, batch, false);
        Ok(())
    }

    /// Puts the reaction of the account on a message, or takes it off when
    /// `emoji` is empty.
    pub async fn react(self: &Arc<Self>, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let room = self.room(chat)?;
        event_id(message)?;
        let key = match emoji.strip_prefix(CUSTOM) {
            Some(address) => self.custom_reaction(&room, address).await?,
            None => self.allowed_reaction(&room, emoji).await?,
        };
        let mut own = self.links.reactions_by(chat, message, self.me.as_str());
        if own.iter().any(|(_, there)| bare(there) == bare(&key)) {
            return Ok(());
        }
        // Where a message takes a single reaction of each person, the bridge
        // would take the new one off again with the old one.
        let most = match self.bridge(&room).await.features.map_or(0, |features| features.reaction_count) as usize {
            _ if key.is_empty() => 0,
            0 => usize::MAX,
            most => most - 1,
        };
        let done = self.replace_reaction(&room, message, &key, own.drain(..own.len().saturating_sub(most))).await;
        let mut batch = self.batch(chat);
        if let Ok(Some(row)) = &done {
            batch.apply(Mapped::Reaction(row.clone()), None, false);
        }
        batch.refresh_reactions(message);
        self.settle(&room, batch, false);
        done.map(|_| ())
    }

    /// Takes the reactions `old` off, one after the other, and then puts the
    /// new one.
    async fn replace_reaction(
        &self,
        room: &Room,
        message: &str,
        key: &str,
        old: impl Iterator<Item = (String, String)>,
    ) -> Result<Option<ReactionRow>> {
        for (id, _) in old {
            let redacted = room.redact(&event_id(&id)?, None, None).await;
            redacted.map_err(|e| errors::refused(e.into())).context(say::REACTION_KEPT)?;
            self.links.remove_reaction(&id);
        }
        if key.is_empty() {
            return Ok(None);
        }
        let mut content = json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": message, "key": key}});
        if key.starts_with(ADDRESS)
            && let Some(code) = self.emoji_code(key).await
        {
            content["com.beeper.reaction.shortcode"] = code.into();
        }
        let sent = room.send_raw("m.reaction", content).await.map_err(errors::refused).context(say::NO_REACTION)?;
        let id = sent.response.event_id.to_string();
        Ok(Some(ReactionRow { id, target: message.into(), sender: self.me.to_string(), key: key.into() }))
    }

    /// An emoji as the network writes it, when it is one it takes.
    async fn allowed_reaction(&self, room: &Room, emoji: &str) -> Result<String> {
        let Some(features) = self.bridge(room).await.features else { return Ok(emoji.to_string()) };
        if emoji.is_empty() || features.allowed_reactions.is_empty() {
            return Ok(emoji.to_string());
        }
        let known = features.allowed_reactions.iter().find(|allowed| bare(allowed) == bare(emoji));
        known.cloned().ok_or_else(|| Refused(say::REACTION_NOT_ALLOWED.into()).into())
    }

    /// The address of a picture as the key of a reaction.
    async fn custom_reaction(&self, room: &Room, address: &str) -> Result<String> {
        let bridge = self.bridge(room).await;
        let taken = match &bridge.features {
            Some(features) => features.custom_emoji_reactions,
            None => bridge.network.is_none(),
        };
        if !taken || !OwnedMxcUri::from(address).is_valid() {
            return Err(Refused(say::REACTION_NOT_ALLOWED.into()).into());
        }
        Ok(address.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_in_seconds() {
        let ago = |seconds: i64| now() - seconds * 1000;
        assert!(!too_late(ago(1_000_000), None));
        assert!(!too_late(ago(50), Some(60)));
        assert!(too_late(ago(70), Some(60)));
        // A clock that is behind the server does not refuse anything.
        assert!(!too_late(ago(-500), Some(60)));
    }
}
