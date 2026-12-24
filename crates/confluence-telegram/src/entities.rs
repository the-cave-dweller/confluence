//! Formatting: stretches of a text that are bold, a link and so on. The daemon
//! counts them in code points and Telegram in UTF-16 units.

use grammers_tl_types as tl;
use confluence_core::model::TextEntity;

use crate::shared::Shared;

/// The formatting of a text as it goes out, or `None` when there is none. What
/// the server finds by itself in every text (addresses, hashtags, names after
/// an @) is left to it. Custom emoji only go with the right to send them;
/// without it the plain character in their place does.
pub fn sent(
    shared: &Shared,
    body: &str,
    all: &[TextEntity],
    custom: bool,
) -> Option<Vec<tl::enums::MessageEntity>> {
    if all.is_empty() {
        return None;
    }
    let chars: Vec<char> = body.chars().collect();
    let mut units = vec![0i32];
    for c in &chars {
        units.push(units[units.len() - 1] + c.len_utf16() as i32);
    }
    let mut out: Vec<(i32, i32, tl::enums::MessageEntity)> = Vec::new();
    for entity in all {
        let mut start = entity.start as usize;
        let mut end = start.saturating_add(entity.len as usize).min(chars.len());
        while start < end && chars[start].is_whitespace() {
            start += 1;
        }
        while start < end && chars[end - 1].is_whitespace() {
            end -= 1;
        }
        if start >= end {
            continue;
        }
        let covered: String = chars[start..end].iter().collect();
        let (offset, length) = (units[start], units[end] - units[start]);
        if let Some(entity) = one(shared, entity, &covered, offset, length, custom) {
            out.push((offset, length, entity));
        }
    }
    // Those around others come before them.
    out.sort_by_key(|(offset, length, _)| (*offset, -length));
    let out: Vec<_> = out.into_iter().map(|(.., entity)| entity).collect();
    (!out.is_empty()).then_some(out)
}

fn one(
    shared: &Shared,
    entity: &TextEntity,
    covered: &str,
    offset: i32,
    length: i32,
    custom: bool,
) -> Option<tl::enums::MessageEntity> {
    let value = entity.value.as_deref().filter(|v| !v.is_empty());
    Some(match entity.kind.as_str() {
        "bold" => tl::types::MessageEntityBold { offset, length }.into(),
        "italic" => tl::types::MessageEntityItalic { offset, length }.into(),
        "underline" => tl::types::MessageEntityUnderline { offset, length }.into(),
        "strike" => tl::types::MessageEntityStrike { offset, length }.into(),
        "code" => tl::types::MessageEntityCode { offset, length }.into(),
        "pre" => {
            tl::types::MessageEntityPre { offset, length, language: value.unwrap_or_default().to_string() }.into()
        }
        "quote" => tl::types::MessageEntityBlockquote { collapsed: false, offset, length }.into(),
        "spoiler" => tl::types::MessageEntitySpoiler { offset, length }.into(),
        "link" => {
            let url = value.filter(|v| *v != covered)?.to_string();
            tl::types::MessageEntityTextUrl { offset, length, url }.into()
        }
        "mention" if !covered.starts_with('@') => {
            let user_id = shared.peer(value?.parse().ok()?)?.input_user()?;
            tl::types::InputMessageEntityMentionName { offset, length, user_id }.into()
        }
        "emoji" if custom => {
            let document_id = entity.emoji.as_deref()?.strip_prefix("emoji:")?.parse().ok()?;
            tl::types::MessageEntityCustomEmoji { offset, length, document_id }.into()
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use tl::enums::MessageEntity as E;

    use super::*;
    use crate::tests::bench;

    fn entity(kind: &str, start: u32, len: u32, value: Option<&str>) -> TextEntity {
        TextEntity { start, len, kind: kind.into(), value: value.map(str::to_string), emoji: None }
    }

    /// Offset, length and kind of what goes out.
    fn spans(sent: Option<Vec<E>>) -> Vec<(i32, i32, &'static str)> {
        sent.unwrap_or_default()
            .iter()
            .map(|e| match e {
                E::Bold(e) => (e.offset, e.length, "bold"),
                E::Italic(e) => (e.offset, e.length, "italic"),
                E::TextUrl(e) => (e.offset, e.length, "link"),
                E::InputMessageEntityMentionName(e) => (e.offset, e.length, "mention"),
                E::CustomEmoji(e) => (e.offset, e.length, "emoji"),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// What the daemon would be told about what was sent.
    fn received(body: &str, sent: &[E]) -> Vec<TextEntity> {
        let code_points = |units: i32| {
            let mut left = units;
            body.chars().take_while(|c| { left -= c.len_utf16() as i32; left >= 0 }).count() as u32
        };
        let of = |kind: &str, offset: i32, length: i32, value: Option<String>, emoji: Option<String>| {
            let start = code_points(offset);
            TextEntity { start, len: code_points(offset + length) - start, kind: kind.into(), value, emoji }
        };
        let user = |u: &tl::enums::InputUser| match u {
            tl::enums::InputUser::User(u) => Some(u.user_id.to_string()),
            _ => None,
        };
        sent.iter()
            .map(|e| match e {
                E::Bold(e) => of("bold", e.offset, e.length, None, None),
                E::Italic(e) => of("italic", e.offset, e.length, None, None),
                E::Underline(e) => of("underline", e.offset, e.length, None, None),
                E::Strike(e) => of("strike", e.offset, e.length, None, None),
                E::Code(e) => of("code", e.offset, e.length, None, None),
                E::Pre(e) => of("pre", e.offset, e.length, Some(e.language.clone()), None),
                E::Blockquote(e) => of("quote", e.offset, e.length, None, None),
                E::Spoiler(e) => of("spoiler", e.offset, e.length, None, None),
                E::TextUrl(e) => of("link", e.offset, e.length, Some(e.url.clone()), None),
                E::InputMessageEntityMentionName(e) => of("mention", e.offset, e.length, user(&e.user_id), None),
                E::CustomEmoji(e) => of("emoji", e.offset, e.length, None, Some(format!("emoji:{}", e.document_id))),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[tokio::test]
    async fn sent_offsets_count_utf16() {
        let b = bench("entities-units");
        // Every emoji is one code point and two units.
        let body = "🎉🎉 bold 🎉 slanted";
        let all = [entity("italic", 10, 7, None), entity("bold", 3, 4, None)];
        assert_eq!(spans(sent(&b.shared, body, &all, false)), [(5, 4, "bold"), (13, 7, "italic")]);
        // Blanks at the ends stay out, and nothing reaches past the text.
        let all = [entity("bold", 2, 6, None), entity("italic", 10, 90, None), entity("bold", 60, 3, None)];
        assert_eq!(spans(sent(&b.shared, body, &all, false)), [(5, 4, "bold"), (13, 7, "italic")]);
        assert!(sent(&b.shared, body, &[entity("bold", 2, 1, None), entity("bold", 3, 0, None)], false).is_none());
        // What goes around another one comes first.
        let all = [entity("italic", 3, 2, None), entity("bold", 3, 4, None)];
        assert_eq!(spans(sent(&b.shared, body, &all, false)), [(5, 4, "bold"), (5, 2, "italic")]);
        assert!(sent(&b.shared, body, &[], false).is_none());
    }

    #[tokio::test]
    async fn a_plain_address_is_not_a_text_link() {
        let b = bench("entities-links");
        let body = "https://example.org or here #tag me@example.org";
        let all = [
            entity("link", 0, 19, Some("https://example.org")),
            entity("link", 23, 4, Some("https://example.org/there")),
            entity("link", 23, 4, None),
            entity("hashtag", 28, 4, None),
            entity("email", 33, 14, None),
        ];
        let out = sent(&b.shared, body, &all, false).unwrap();
        let [E::TextUrl(link)] = out.as_slice() else { panic!("{out:?}") };
        assert_eq!((link.offset, link.length, link.url.as_str()), (23, 4, "https://example.org/there"));
    }

    #[tokio::test]
    async fn a_mention_by_name_carries_the_user() {
        let b = bench("entities-mentions");
        let mention = |value| [entity("mention", 0, 3, Some(value))];
        let out = sent(&b.shared, "Ana!", &mention("5"), false).unwrap();
        let [E::InputMessageEntityMentionName(m)] = out.as_slice() else { panic!("{out:?}") };
        let tl::enums::InputUser::User(user) = &m.user_id else { panic!() };
        assert_eq!((m.offset, m.length, user.user_id, user.access_hash), (0, 3, 5, 50));
        // The server knows whose this is, and nobody knows who that is.
        assert!(sent(&b.shared, "@ana", &mention("5"), false).is_none());
        assert!(sent(&b.shared, "Eva!", &mention("77"), false).is_none());
    }

    #[tokio::test]
    async fn custom_emoji_need_the_right() {
        let b = bench("entities-emoji");
        let all = [TextEntity { emoji: Some("emoji:900".into()), ..entity("emoji", 3, 1, None) }];
        assert!(sent(&b.shared, "hi 🎉", &all, false).is_none());
        assert_eq!(spans(sent(&b.shared, "hi 🎉", &all, true)), [(3, 2, "emoji")]);
    }

    #[tokio::test]
    async fn an_emoji_goes_by_its_name_and_not_by_its_file() {
        let b = bench("entities-emoji-name");
        let file = entity("emoji", 0, 1, Some("/media/emoji-900.webp"));
        assert!(sent(&b.shared, "🎉", std::slice::from_ref(&file), true).is_none());
        let named = TextEntity { emoji: Some("emoji:900".into()), ..file };
        let out = sent(&b.shared, "🎉", &[named], true).unwrap();
        assert!(matches!(out.as_slice(), [E::CustomEmoji(e)] if e.document_id == 900));
    }

    #[tokio::test]
    async fn received_then_sent_is_the_same() {
        let b = bench("entities-round");
        let body = "🎉 one 🎉 two 🎉";
        let kinds = ["bold", "italic", "underline", "strike", "code", "quote", "spoiler"];
        let mut all: Vec<_> = kinds.iter().map(|kind| entity(kind, 2, 5, None)).collect();
        all.push(entity("pre", 2, 5, Some("rust")));
        all.push(entity("link", 2, 5, Some("https://example.org")));
        all.push(entity("mention", 2, 3, Some("5")));
        all.push(TextEntity { emoji: Some("emoji:900".into()), ..entity("emoji", 12, 1, None) });
        let out = sent(&b.shared, body, &all, true).unwrap();
        assert_eq!(received(body, &out), all);
        assert_eq!(sent(&b.shared, body, &received(body, &out), true), Some(out));
    }
}
