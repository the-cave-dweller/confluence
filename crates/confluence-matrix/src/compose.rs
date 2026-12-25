//! What goes into a message that is sent, besides its words: the formatting
//! that its network takes, the people it names, and what it says of an address.

use std::collections::{BTreeSet, HashMap};
use std::io::Cursor;

use confluence_core::model::{LinkPreview, TextEntity};
use matrix_sdk::Room;
use matrix_sdk::ruma::events::Mentions;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::{
    FormattedBody, RoomMessageEventContentWithoutRelation, TextMessageEventContent,
};
use matrix_sdk::ruma::{OwnedUserId, UserId};
use mime::Mime;
use serde_json::Value;

use crate::backend::Session;
use crate::caps::RoomFeatures;
use crate::timeline::{ADDRESS, CUSTOM};
use crate::{format, mapping, media, packs};

/// The word that calls everybody in a room.
const EVERYBODY: &str = "@room";

/// Some words as they are sent.
#[derive(Debug, Default)]
pub struct Prepared {
    pub body: String,
    pub entities: Vec<TextEntity>,
    pub html: Option<String>,
    /// Whom they call, if anybody.
    pub mentions: Option<Mentions>,
}

impl Prepared {
    pub fn text(&self) -> RoomMessageEventContentWithoutRelation {
        match &self.html {
            Some(html) => RoomMessageEventContentWithoutRelation::text_html(&self.body, html),
            None => RoomMessageEventContentWithoutRelation::text_plain(&self.body),
        }
    }

    /// The same for what stands under a file, or nothing when it is empty.
    pub fn caption(&self) -> Option<TextMessageEventContent> {
        let content = match &self.html {
            Some(html) => TextMessageEventContent::html(&self.body, html),
            None => TextMessageEventContent::plain(&self.body),
        };
        (!self.body.trim().is_empty()).then_some(content)
    }

    pub fn formatted(&self) -> Option<FormattedBody> {
        self.html.clone().map(FormattedBody::html)
    }
}

/// Whether a text calls everybody.
fn calls_everybody(body: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-');
    body.match_indices(EVERYBODY).any(|(at, _)| {
        let after = body[at + EVERYBODY.len()..].chars().next();
        !body[..at].ends_with(word) && !after.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | ':'))
    })
}

impl Session {
    /// Readies some words for a chat. `features` is what its bridge says that
    /// the network takes.
    pub async fn prepared(
        &self,
        room: &Room,
        features: Option<&RoomFeatures>,
        body: &str,
        entities: &[TextEntity],
    ) -> Prepared {
        let nothing = HashMap::new();
        let levels = features.map_or(&nothing, |features| &features.formatting);
        let mut entities = entities.to_vec();
        // Without the word of the bridge, a picture is a risk: its description
        // may be all that arrives.
        if features.is_some() && levels.get("custom_emoji").is_none_or(|level| *level < 1) {
            entities.retain(|entity| entity.kind != "emoji");
        }
        self.address_emoji(&mut entities).await;
        let (body, entities) = format::taken(body, &entities, levels);
        let named: BTreeSet<OwnedUserId> =
            format::mentioned(&entities).filter_map(|user| UserId::parse(user).ok()).collect();
        let mut mentions = Mentions::with_user_ids(named);
        mentions.room = calls_everybody(&body) && self.may_call_everybody(room).await;
        let called = mentions.room || !mentions.user_ids.is_empty();
        let html = format::to_html(&body, &entities);
        Prepared { body, entities, html, mentions: called.then_some(mentions) }
    }

    async fn may_call_everybody(&self, room: &Room) -> bool {
        let own = room.get_member_no_sync(&self.me).await.ok().flatten();
        own.is_some_and(|own| own.can_trigger_room_notification())
    }

    /// Finds the address of the emoji of which only the file is known.
    async fn address_emoji(&self, entities: &mut [TextEntity]) {
        for entity in entities.iter_mut().filter(|entity| entity.kind == "emoji") {
            let known = entity.emoji.as_deref().and_then(|emoji| emoji.strip_prefix(CUSTOM));
            if known.is_some_and(|address| address.starts_with(ADDRESS)) {
                continue;
            }
            let Some(path) = &entity.value else { continue };
            let Ok(data) = tokio::fs::read(path).await else { continue };
            let address = self.links.pack_images_with(&packs::hash(&data)).into_iter().next();
            entity.emoji = address.map(|address| format!("{CUSTOM}{address}")).or(entity.emoji.take());
        }
    }

    /// Gives the server a file for a room, locked when the room is encrypted.
    pub async fn upload_for(&self, room: &Room, mime: &Mime, data: Vec<u8>) -> matrix_sdk::Result<MediaSource> {
        if room.latest_encryption_state().await?.is_encrypted() {
            let mut data = Cursor::new(data);
            Ok(MediaSource::Encrypted(Box::new(self.client.upload_encrypted_file(&mut data).await?)))
        } else {
            Ok(MediaSource::Plain(self.client.media().upload(mime, data, None).await?.content_uri))
        }
    }

    /// What a message says of an address in it. A picture that cannot go along
    /// does not hold the message back.
    pub async fn told_preview(&self, room: &Room, preview: &LinkPreview) -> Value {
        let mut picture = None;
        if let Some(path) = &preview.image
            && let Ok(data) = tokio::fs::read(path).await
            && let Some(mime) = media::picture_mime(&data).filter(|_| data.len() as u64 <= mapping::LARGEST_PREVIEW)
        {
            let size = data.len() as u64;
            match self.upload_for(room, &mime, data).await {
                Ok(source) => picture = Some((source, size)),
                Err(e) => log::info!("[matrix] the picture of an address stays out of a message: {e}"),
            }
        }
        mapping::preview_content(preview, picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everybody_is_called_by_a_word_of_its_own() {
        for text in ["@room", "hi @room!", "(@room)", "@room, look", "@room."] {
            assert!(calls_everybody(text), "{text}");
        }
        for text in ["", "room", "@rooms", "me@room.org", "@room:example.org", "@room_1"] {
            assert!(!calls_everybody(text), "{text}");
        }
    }
}
