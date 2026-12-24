//! Formatting: stretches of a text that are bold, a link and so on. The daemon
//! counts them in code points and Telegram in UTF-16 units, where most emoji
//! take two.

use grammers_tl_types as tl;
use confluence_core::model::TextEntity;
use tl::enums::MessageEntity as E;

use crate::emoji;
use crate::shared::Shared;

/// An address the way a browser wants it.
fn address(text: &str) -> String {
    let scheme = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let whole = text.split_once("://").is_some_and(|(before, _)| scheme(before));
    if whole { text.to_string() } else { format!("https://{text}") }
}

/// The formatting of a text that arrived, by where it starts; what goes around
/// something else comes before it. `people` tells whose a public name is, and
/// `emoji` where the picture of a custom emoji is.
pub fn received(
    text: &str,
    all: Option<&[E]>,
    people: &dyn Fn(&str) -> Option<i64>,
    emoji: &dyn Fn(i64) -> Option<String>,
) -> Vec<TextEntity> {
    let Some(all) = all.filter(|all| !all.is_empty()) else { return Vec::new() };
    let chars: Vec<char> = text.chars().collect();
    // The code point at every unit, and whether the unit is in its middle.
    let mut units: Vec<(usize, bool)> = Vec::with_capacity(text.len() + 1);
    for (i, c) in chars.iter().enumerate() {
        units.extend((0..c.len_utf16()).map(|n| (i, n > 0)));
    }
    units.push((chars.len(), false));
    let point = |unit: i64| units[usize::try_from(unit).unwrap_or(0).min(units.len() - 1)];
    let mut out: Vec<TextEntity> = all
        .iter()
        .filter_map(|e| {
            let (offset, length) = (i64::from(e.offset()), i64::from(e.length()));
            let start = point(offset).0;
            let (end, inside) = point(offset + length.max(0));
            let end = end + usize::from(inside);
            if start >= end {
                return None;
            }
            let covered = || chars[start..end].iter().collect::<String>();
            let (kind, value, name) = of_kind(e, &covered, people, emoji)?;
            let value = value.filter(|v| !v.is_empty());
            Some(TextEntity { start: start as u32, len: (end - start) as u32, kind: kind.into(), value, emoji: name })
        })
        .collect();
    out.sort_by_key(|e| (e.start, std::cmp::Reverse(e.len)));
    out
}

/// The daemon's word for a kind of formatting, what goes with it, and the name
/// of a custom emoji. `None` for what the text says well enough by itself.
fn of_kind(
    entity: &E,
    covered: &dyn Fn() -> String,
    people: &dyn Fn(&str) -> Option<i64>,
    emoji: &dyn Fn(i64) -> Option<String>,
) -> Option<(&'static str, Option<String>, Option<String>)> {
    let plain = |kind| Some((kind, None, None));
    let with = |kind, value: Option<String>| Some((kind, value, None));
    match entity {
        E::Bold(_) => plain("bold"),
        E::Italic(_) => plain("italic"),
        E::Underline(_) => plain("underline"),
        E::Strike(_) => plain("strike"),
        E::Code(_) => plain("code"),
        E::Spoiler(_) => plain("spoiler"),
        E::Blockquote(_) => plain("quote"),
        E::Pre(e) => with("pre", Some(e.language.clone())),
        E::Url(_) => with("link", Some(address(&covered()))),
        E::TextUrl(e) => with("link", Some(e.url.clone())),
        E::Mention(_) => with("mention", people(covered().trim_start_matches('@')).map(|id| id.to_string())),
        E::MentionName(e) => with("mention", Some(e.user_id.to_string())),
        E::Hashtag(_) | E::Cashtag(_) => plain("hashtag"),
        E::BotCommand(_) => plain("command"),
        E::Email(_) => plain("email"),
        E::Phone(_) => plain("phone"),
        E::CustomEmoji(e) => Some(("emoji", emoji(e.document_id), Some(format!("emoji:{}", e.document_id)))),
        _ => None,
    }
}

/// The formatting of a text once the blanks around it are gone.
pub fn trimmed(text: &str, all: Vec<TextEntity>) -> Vec<TextEntity> {
    let front = text.chars().take_while(|c| c.is_whitespace()).count() as u32;
    let left = text.trim().chars().count() as u32;
    let moved = |e: TextEntity| {
        let end = (e.start + e.len).saturating_sub(front).min(left);
        let start = e.start.saturating_sub(front);
        (start < end).then(|| TextEntity { start, len: end - start, ..e })
    };
    all.into_iter().filter_map(moved).collect()
}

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
            let url = value.filter(|v| *v != covered && *v != address(covered))?.to_string();
            tl::types::MessageEntityTextUrl { offset, length, url }.into()
        }
        "mention" if !covered.starts_with('@') => {
            let user_id = shared.peer(value?.parse().ok()?)?.input_user()?;
            tl::types::InputMessageEntityMentionName { offset, length, user_id }.into()
        }
        "emoji" if custom => {
            let document_id = emoji::document(shared, entity.emoji.as_deref()?)?;
            tl::types::MessageEntityCustomEmoji { offset, length, document_id }.into()
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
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

    /// What the daemon is told about a text, whose names are all of one person.
    fn heard(body: &str, all: &[E]) -> Vec<TextEntity> {
        received(body, Some(all), &|name| (name == "ana").then_some(5), &|_| None)
    }

    /// What was sent, as the server sends it on.
    fn passed_on(sent: &[E]) -> Vec<E> {
        let named = |e: &E| match e {
            E::InputMessageEntityMentionName(e) => {
                let tl::enums::InputUser::User(user) = &e.user_id else { panic!("{e:?}") };
                tl::types::MessageEntityMentionName { offset: e.offset, length: e.length, user_id: user.user_id }.into()
            }
            other => other.clone(),
        };
        sent.iter().map(named).collect()
    }

    fn bold(offset: i32, length: i32) -> E {
        tl::types::MessageEntityBold { offset, length }.into()
    }

    #[test]
    fn offsets_after_an_emoji_are_code_points() {
        // A flag is two code points of two units each.
        assert_eq!(heard("🇪🇸 bold 🎉", &[bold(5, 4)]), [entity("bold", 3, 4, None)]);
        assert_eq!(heard("ñandú 🎉 x", &[bold(9, 1)]), [entity("bold", 8, 1, None)]);
        assert!(heard("🎉", &[]).is_empty() && received("x", None, &|_| None, &|_| None).is_empty());
    }

    #[test]
    fn a_cut_surrogate_moves_outwards() {
        // From the middle of one emoji to the middle of another.
        assert_eq!(heard("a🎉b🎉c", &[bold(2, 3)]), [entity("bold", 1, 3, None)]);
        assert_eq!(heard("🎉", &[bold(1, 1)]), [entity("bold", 0, 1, None)]);
    }

    #[test]
    fn entities_past_the_end_are_cut() {
        assert_eq!(heard("🎉 ab", &[bold(3, 90)]), [entity("bold", 2, 2, None)]);
        let expected = [entity("bold", 0, 2, None), entity("bold", 1, 1, None)];
        assert_eq!(heard("ab", &[bold(-3, 90), bold(1, i32::MAX)]), expected);
        assert!(heard("ab", &[bold(2, 1), bold(7, 3), bold(0, 0), bold(1, -1)]).is_empty());
        assert!(heard("", &[bold(0, 1)]).is_empty());
    }

    #[test]
    fn each_kind_maps() {
        let at = |e: fn(i32, i32) -> E| heard("abcd", &[e(1, 2)]).into_iter().map(|e| (e.kind, e.value)).next();
        let is = |kind: &str| Some((kind.to_string(), None));
        let with = |kind: &str, value: &str| Some((kind.to_string(), Some(value.to_string())));
        use tl::types as t;
        assert_eq!(at(|offset, length| t::MessageEntityBold { offset, length }.into()), is("bold"));
        assert_eq!(at(|offset, length| t::MessageEntityItalic { offset, length }.into()), is("italic"));
        assert_eq!(at(|offset, length| t::MessageEntityUnderline { offset, length }.into()), is("underline"));
        assert_eq!(at(|offset, length| t::MessageEntityStrike { offset, length }.into()), is("strike"));
        assert_eq!(at(|offset, length| t::MessageEntityCode { offset, length }.into()), is("code"));
        assert_eq!(at(|offset, length| t::MessageEntitySpoiler { offset, length }.into()), is("spoiler"));
        assert_eq!(
            at(|offset, length| t::MessageEntityBlockquote { collapsed: true, offset, length }.into()),
            is("quote")
        );
        assert_eq!(at(|offset, length| t::MessageEntityHashtag { offset, length }.into()), is("hashtag"));
        assert_eq!(at(|offset, length| t::MessageEntityCashtag { offset, length }.into()), is("hashtag"));
        assert_eq!(at(|offset, length| t::MessageEntityBotCommand { offset, length }.into()), is("command"));
        assert_eq!(at(|offset, length| t::MessageEntityEmail { offset, length }.into()), is("email"));
        assert_eq!(at(|offset, length| t::MessageEntityPhone { offset, length }.into()), is("phone"));
        assert_eq!(at(|offset, length| t::MessageEntityUrl { offset, length }.into()), with("link", "https://bc"));
        assert_eq!(
            at(|offset, length| t::MessageEntityTextUrl { offset, length, url: "http://x.y".into() }.into()),
            with("link", "http://x.y")
        );
        assert_eq!(
            at(|offset, length| t::MessageEntityMentionName { offset, length, user_id: 7 }.into()),
            with("mention", "7")
        );
        let pre = |language: &str| [t::MessageEntityPre { offset: 0, length: 4, language: language.into() }.into()];
        assert_eq!(heard("abcd", &pre("rust")), [entity("pre", 0, 4, Some("rust"))]);
        assert_eq!(heard("abcd", &pre("")), [entity("pre", 0, 4, None)]);
        // What the text says well enough.
        assert_eq!(at(|offset, length| t::MessageEntityUnknown { offset, length }.into()), None);
        assert_eq!(at(|offset, length| t::MessageEntityBankCard { offset, length }.into()), None);

        // Of names only those that are known lead to somebody.
        let mention = |offset, length| t::MessageEntityMention { offset, length }.into();
        assert_eq!(
            heard("@ana @eva", &[mention(0, 4), mention(5, 4)]),
            [entity("mention", 0, 4, Some("5")), entity("mention", 5, 4, None)]
        );
        // An address that says how it is read stays as it is.
        let url = |text: &str| {
            let length = text.len() as i32;
            heard(text, &[t::MessageEntityUrl { offset: 0, length }.into()]).remove(0).value.unwrap()
        };
        assert_eq!(url("http://a.org"), "http://a.org");
        assert_eq!(url("a.org/?to=http://b.org"), "https://a.org/?to=http://b.org");

        // A custom emoji has its name always, and its picture once that is here.
        let emoji = [t::MessageEntityCustomEmoji { offset: 0, length: 2, document_id: 900 }.into()];
        let named = TextEntity { emoji: Some("emoji:900".into()), ..entity("emoji", 0, 1, None) };
        assert_eq!(heard("🎉", &emoji), std::slice::from_ref(&named));
        let drawn = received("🎉", Some(&emoji), &|_| None, &|id| Some(format!("/media/{id}.webp")));
        assert_eq!(drawn, [TextEntity { value: Some("/media/900.webp".into()), ..named }]);
    }

    #[test]
    fn a_trimmed_caption_shifts_its_entities() {
        let text = "\n 🎉 bold \n";
        let all = heard(text, &[bold(5, 4), bold(0, 2), bold(5, 90)]);
        assert_eq!(all.len(), 3);
        assert_eq!(trimmed(text, all), [entity("bold", 2, 4, None), entity("bold", 2, 4, None)]);
        assert!(trimmed("  ", heard("  ", &[bold(0, 2)])).is_empty());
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
        let back = heard(body, &passed_on(&out));
        assert_eq!(back, all);
        assert_eq!(sent(&b.shared, body, &back, true), Some(out));
    }
}
