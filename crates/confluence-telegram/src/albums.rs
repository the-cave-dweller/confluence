//! Several files as one item. What holds for a message that is sent (see
//! `outgoing`) holds for each of them: it has its own number, and it is found
//! again on its own.

use std::sync::atomic::AtomicU64;

use anyhow::{Context, Result};
use grammers_tl_types as tl;
use confluence_core::backend::SendFailed;
use confluence_core::model::*;

use crate::backend::{Carried, Leaving, Telegram};
use crate::ids::ChatRef;
use crate::link::{Link, cause, random_id};
use crate::outgoing::{self, Request};
use crate::shared::{Shared, now_ms};
use crate::store::Token;
use crate::{caps, entities, errors, media, words};

/// What may be in one album.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sort {
    /// Photos and videos.
    Seen,
    Files,
    Music,
    /// Nothing else.
    Alone,
}

/// Goes by what the file became: a picture that cannot be a photo is a file.
fn sort(media: &tl::enums::InputMedia) -> Sort {
    use tl::enums::{DocumentAttribute as A, InputMedia as M};
    let (once, d) = match media {
        M::UploadedPhoto(p) => return if p.ttl_seconds.is_some() { Sort::Alone } else { Sort::Seen },
        M::UploadedDocument(d) => (d.ttl_seconds.is_some(), d),
        _ => return Sort::Alone,
    };
    let any = |is: fn(&A) -> bool| d.attributes.iter().any(is);
    let moves = !d.force_file && (d.mime_type == "image/gif" || any(|a| matches!(a, A::Animated)));
    let round = any(|a| matches!(a, A::Video(v) if v.round_message));
    if once || moves || round || any(|a| matches!(a, A::Sticker(_)) || matches!(a, A::Audio(a) if a.voice)) {
        Sort::Alone
    } else if any(|a| matches!(a, A::Audio(_))) {
        Sort::Music
    } else if any(|a| matches!(a, A::Video(_))) && !d.force_file {
        Sort::Seen
    } else {
        Sort::Files
    }
}

/// Cuts a list of files into albums, by their places in it. The order stays.
fn album_groups<'a>(items: impl IntoIterator<Item = &'a tl::enums::InputMedia>) -> Vec<Vec<usize>> {
    let mut groups: Vec<(Sort, Vec<usize>)> = Vec::new();
    for (place, item) in items.into_iter().enumerate() {
        let sort = sort(item);
        match groups.last_mut() {
            Some((of, group)) if *of == sort && sort != Sort::Alone && group.len() < caps::ALBUM as usize => {
                group.push(place);
            }
            _ => groups.push((sort, vec![place])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// One file of an album.
struct Part {
    media: OutgoingMedia,
    token: Token,
    carried: Carried,
    file: tl::enums::InputMedia,
    /// Whether it went up for an earlier try.
    kept: bool,
}

fn album_request<'a>(
    shared: &Shared,
    to: &ChatRef,
    parts: impl IntoIterator<Item = (&'a OutgoingMedia, tl::enums::InputMedia, i64)>,
    options: &SendOptions,
) -> Result<tl::functions::messages::SendMultiMedia> {
    let custom = shared.may_send_custom_emoji(to.peer);
    let single = |(about, media, random_id): (&OutgoingMedia, _, _)| {
        let message = about.caption.clone().unwrap_or_default();
        let entities = entities::sent(shared, &message, &about.entities, custom);
        tl::types::InputSingleMedia { media, random_id, message, entities }.into()
    };
    Ok(tl::functions::messages::SendMultiMedia {
        silent: options.silent,
        background: false,
        clear_draft: true,
        noforwards: false,
        update_stickersets_order: false,
        invert_media: false,
        allow_paid_floodskip: false,
        peer: shared.input(to.peer)?,
        reply_to: outgoing::reply(shared, to, options)?,
        multi_media: parts.into_iter().map(single).collect(),
        schedule_date: outgoing::schedule_date(options),
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
    })
}

/// A file that the server has, as a message carries it.
fn known(file: &tl::enums::MessageMedia, spoiler: bool) -> Option<tl::enums::InputMedia> {
    use tl::enums::MessageMedia as M;
    let document = |d: &tl::enums::Document| match d {
        tl::enums::Document::Document(d) => Some(tl::enums::InputDocument::from(tl::types::InputDocument {
            id: d.id,
            access_hash: d.access_hash,
            file_reference: d.file_reference.clone(),
        })),
        tl::enums::Document::Empty(_) => None,
    };
    match file {
        M::Photo(m) => {
            let Some(tl::enums::Photo::Photo(p)) = &m.photo else { return None };
            let (id, access_hash, file_reference) = (p.id, p.access_hash, p.file_reference.clone());
            let video = m.video.as_ref().filter(|_| m.live_photo).and_then(document);
            let id = tl::types::InputPhoto { id, access_hash, file_reference }.into();
            let live_photo = video.is_some();
            Some(tl::types::InputMediaPhoto { spoiler, live_photo, id, ttl_seconds: None, video }.into())
        }
        M::Document(m) => {
            let id = document(m.document.as_ref()?)?;
            let sent = tl::types::InputMediaDocument {
                spoiler,
                id,
                video_cover: None,
                video_timestamp: None,
                ttl_seconds: None,
                query: None,
            };
            Some(sent.into())
        }
        _ => None,
    }
}

/// Makes a file of the server out of one that went up. It lets go of the parts
/// after a while; those that have just gone up are not what it misses.
async fn turned(shared: &Shared, link: &Link, to: ChatRef, part: &mut Part) -> Result<tl::enums::InputMedia> {
    loop {
        match media::turn_into_file(shared, link, to, part.file.clone()).await {
            Err(e) if part.kept && cause(&e).is_some_and(errors::lost_parts) => {
                media::forget_upload(shared, &part.token.local_id);
                let again = media::outgoing(shared, link, to, &part.media).await?;
                (part.file, part.kept) = (again.media, again.kept);
            }
            file => return known(&file?, part.media.spoiler).context(words::NOT_ACCEPTED),
        }
    }
}

/// Sends the files of an album in one request. What becomes of each is told
/// apart; an error counts for all of them.
async fn send_together(
    telegram: &Telegram,
    link: &Link,
    to: ChatRef,
    parts: &mut [&mut Part],
    options: &SendOptions,
) -> Result<Vec<Result<String>>> {
    let shared = telegram.shared();
    let mut files = Vec::new();
    for part in parts.iter_mut() {
        let file = turned(shared, link, to, part).await.map_err(|e| errors::of_upload(e, now_ms()))?;
        files.push(file);
    }
    let singles = parts.iter().zip(files).map(|(part, file)| (&part.media, file, part.token.random_id));
    let request = Request::Album(Box::new(album_request(shared, &to, singles, options)?));
    let names: Vec<String> = parts.iter().map(|part| part.token.local_id.clone()).collect();
    let waiting: Vec<_> = names.iter().map(|name| shared.sending(name)).collect();
    for name in &names {
        shared.store.mark_left(name)?;
    }
    let leaving = Leaving { link, to, token: parts[0].token.clone(), options, draft: AtomicU64::new(0) };
    let answer = telegram.leave(&leaving, request).await;
    if let Ok(answer) = &answer {
        shared.learn_from(answer);
    }
    let mut became = Vec::new();
    for (part, waiting) in parts.iter().zip(waiting) {
        let Part { token, carried, .. } = &**part;
        let sent = answer.as_ref().ok().and_then(|a| outgoing::sent_with(a, token));
        let one = match sent.filter(|s| s.message.is_some() || s.scheduled) {
            Some(sent) => Ok(telegram.sent(token, carried, &sent)),
            None => match (telegram.settled_meanwhile(token, Some(waiting))?, &answer) {
                (Some(id), _) => Ok(id),
                (None, Ok(_)) => Err(errors::unconfirmed()),
                (None, Err(e)) if e.is("RANDOM_ID_DUPLICATE") => {
                    telegram.find_again(link, to, token, carried).await
                }
                (None, Err(_)) => break,
            },
        };
        became.push(one);
    }
    if became.len() < parts.len() {
        return Err(answer.err().map_or_else(errors::unconfirmed, Into::into));
    }
    if answer.is_ok() {
        if options.at.is_none() {
            // An album counts as one message where they come slowly.
            telegram.over(&leaving);
        }
        shared.got_through(link.last_success());
    }
    Ok(became)
}

/// The daemon sends no empty album, and has the sentence for what does not go.
fn nothing() -> SendFailed {
    SendFailed { code: fail::KIND_NOT_ALLOWED, detail: None, retry_at: None }
}

/// Sends files as one item, or as several when they do not go together, and
/// returns the name of the first. What becomes of the others the daemon is told
/// by the names it has for them.
pub async fn send(
    telegram: &Telegram,
    chat: &str,
    items: &[OutgoingMedia],
    options: &SendOptions,
) -> Result<String> {
    let shared = telegram.shared();
    let to = ChatRef::parse(chat)?;
    let tell = |name: &str, id: Option<&str>, failed: Option<SendFailed>| {
        shared.host.send_outcome(&shared.account, chat, name, id, failed);
    };
    let mut first = None;
    let mut left: Vec<(usize, OutgoingMedia)> = Vec::new();
    for (place, item) in items.iter().enumerate() {
        let given = [item.local_id.as_ref(), options.local_id.as_ref().filter(|_| place == 0)];
        let name = given.into_iter().flatten().find(|name| !name.is_empty()).cloned();
        // One without a name is known by its own for as long as this takes.
        let name = name.unwrap_or_else(|| format!("album-{}", random_id()));
        // Asked again for something of which a part is done.
        match shared.store.known_token(&name)?.and_then(|token| token.sent_id) {
            Some(id) if place == 0 => first = Some(id),
            Some(id) => tell(&name, Some(&id), None),
            None => left.push((place, OutgoingMedia { local_id: Some(name), ..item.clone() })),
        }
    }
    if left.is_empty() {
        return first.ok_or_else(|| nothing().into());
    }
    let link = telegram.link()?;
    // A chat nobody knows, or an answer to what is no message there, must not
    // cost an upload.
    // An upload may change the class of a photo and split the album.
    // Only the group with the original first item answers a message, even
    // when some of the items were delivered on an earlier try.
    let further = SendOptions {
        reply_to: None,
        quote: None,
        reply_chat: None,
        effect: None,
        ..options.clone()
    };
    let for_group = |index: usize| if left[index].0 == 0 { options } else { &further };
    album_request(shared, &to, [], for_group(0))?;
    let mut parts = Vec::new();
    for (_, media) in &left {
        let name = media.local_id.as_deref().unwrap_or_default();
        let token = shared.store.token(name, 0, &to.to_string(), options.at, now_ms())?;
        let file = media::outgoing(shared, &link, to, media).await.map_err(|e| errors::of_upload(e, now_ms()))?;
        let carried = Carried { said: file.said, path: Some(media.path.clone()), sticker: None };
        parts.push(Part { media: media.clone(), token, carried, file: file.media, kept: file.kept });
    }
    let groups = album_groups(parts.iter().map(|part| &part.file));
    let mut stopped: Option<SendFailed> = None;
    let mut rest = parts.iter_mut();
    for group in groups {
        let mut parts: Vec<&mut Part> = rest.by_ref().take(group.len()).collect();
        let names: Vec<String> = parts.iter().map(|part| part.token.local_id.clone()).collect();
        if let Some(why) = &stopped {
            // Behind one that did not go, or they would come in another order.
            names.iter().for_each(|name| tell(name, None, Some(why.clone())));
            continue;
        }
        let options = for_group(group[0]);
        let became = match &parts[..] {
            [part] => {
                let item = Outgoing::Media(part.media.clone());
                telegram.deliver(chat, &item, options).await.map(|id| vec![Ok(id)])
            }
            _ => send_together(telegram, &link, to, &mut parts, options).await,
        };
        let became = match became {
            Ok(became) => became,
            // The daemon asks for all of it again.
            Err(e) if left[group[0]].0 == 0 => return Err(e),
            Err(e) => {
                let e = telegram.failed(chat, e);
                let why = e.downcast_ref::<SendFailed>().cloned();
                let why = why.unwrap_or(SendFailed { code: fail::OTHER, detail: None, retry_at: None });
                names.iter().for_each(|name| tell(name, None, Some(why.clone())));
                stopped = Some(why);
                continue;
            }
        };
        for ((place, name), one) in group.iter().map(|at| left[*at].0).zip(&names).zip(became) {
            match one {
                Ok(id) if place == 0 => first = Some(id),
                Err(e) if place == 0 => return Err(e),
                Ok(id) => tell(name, Some(&id), None),
                Err(e) => tell(name, None, telegram.failed(chat, e).downcast_ref::<SendFailed>().cloned()),
            }
        }
    }
    first.ok_or_else(|| nothing().into())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tl::{Deserializable, Serializable};

    use super::*;
    use crate::link::tests::{is_a, rpc, scripted};
    use crate::tests::{Daemon, Scratch, doc, document_media, photo_media, scratch, text, user};
    use confluence_core::backend::{Backend, Host};

    /// A file that went up, as this kind.
    fn up(kind: MediaKind) -> tl::enums::InputMedia {
        let file = tl::enums::InputFile::File(tl::types::InputFile::from_bytes(&[0; 20]).unwrap());
        let document = |mime: &str, attributes| {
            let as_file = kind == MediaKind::File;
            tl::enums::InputMedia::from(media::uploaded_document(file.clone(), mime, attributes, as_file))
        };
        let audio = |voice| tl::types::DocumentAttributeAudio { voice, ..Deserializable::from_bytes(&[0; 8]).unwrap() };
        match kind {
            MediaKind::Image => tl::types::InputMediaUploadedPhoto {
                spoiler: false,
                live_photo: false,
                file: file.clone(),
                stickers: None,
                ttl_seconds: None,
                video: None,
            }
            .into(),
            MediaKind::Video => {
                let shape = tl::types::DocumentAttributeVideo::from_bytes(&[0; 20]).unwrap();
                document("video/mp4", vec![shape.into()])
            }
            MediaKind::Audio => document("audio/mpeg", vec![audio(false).into()]),
            MediaKind::Voice => document("audio/ogg", vec![audio(true).into()]),
            _ => document("application/pdf", Vec::new()),
        }
    }

    fn cut(kinds: &[MediaKind]) -> Vec<Vec<usize>> {
        let all: Vec<_> = kinds.iter().map(|kind| up(*kind)).collect();
        album_groups(&all)
    }

    #[test]
    fn eleven_photos_are_two_albums() {
        let groups = cut(&[MediaKind::Image; 11]);
        assert_eq!(groups, [(0..10).collect::<Vec<_>>(), vec![10]]);
        assert!(cut(&[]).is_empty());
    }

    #[test]
    fn files_and_photos_part() {
        use MediaKind::{Audio, File, Image, Video, Voice};
        let groups = cut(&[Image, Video, File, File, Audio, Audio, Image]);
        assert_eq!(groups, [vec![0, 1], vec![2, 3], vec![4, 5], vec![6]]);
        // Voice messages are never part of one.
        assert_eq!(cut(&[Voice, Voice]), [[0], [1]]);
        // Nor is what plays by itself, or is seen once.
        let tl::enums::InputMedia::UploadedDocument(film) = up(Video) else { panic!() };
        let mut gif = film.clone();
        gif.attributes.push(tl::enums::DocumentAttribute::Animated);
        let once = tl::types::InputMediaUploadedDocument { ttl_seconds: Some(1), ..film.clone() };
        assert_eq!(album_groups(&[film.into(), gif.into(), once.into()]), [[0], [1], [2]]);
    }

    /// An account that is signed in, with these files to send.
    fn files(name: &str, count: usize) -> (Scratch, Arc<Daemon>, Telegram, Vec<OutgoingMedia>) {
        let dir = scratch(name);
        let host = Daemon::at(&dir);
        let telegram = Telegram::new(host.clone(), "tg-1").unwrap();
        telegram.shared().signed_in_as(&user(1, "Me").into()).unwrap();
        telegram.shared().learn(&[user(5, "Ana").into()], &[]);
        let item = |n: usize| {
            let path = dir.path().join(format!("{n}.bin"));
            std::fs::write(&path, vec![1; n + 1]).unwrap();
            let caption = (n == 0).then(|| "All of them".to_string());
            let (path, local_id) = (path.to_string_lossy().into_owned(), Some(format!("local-{n}")));
            OutgoingMedia { kind: MediaKind::File, path, local_id, caption, ..OutgoingMedia::default() }
        };
        let items = (0..count).map(item).collect();
        (dir, host, telegram, items)
    }

    /// What the server says of files that came as messages with these numbers.
    fn arrived(sent: &[(i64, i64)], first: i32) -> tl::enums::Updates {
        let mut updates = Vec::new();
        for (id, (random_id, size)) in (first..).zip(sent) {
            let mut file = doc(i64::from(id), "application/octet-stream", Vec::new());
            file.size = *size;
            let mut message = text(id, 5, if id == first { "All of them" } else { "" });
            (message.out, message.media, message.grouped_id) = (true, Some(document_media(file)), Some(70));
            updates.push(tl::types::UpdateMessageId { id, random_id: *random_id }.into());
            updates.push(tl::types::UpdateNewMessage { message: message.into(), pts: 1, pts_count: 1 }.into());
        }
        tl::types::Updates { updates, users: Vec::new(), chats: Vec::new(), date: 0, seq: 0 }.into()
    }

    fn asked_for(request: &[u8]) -> tl::functions::messages::SendMultiMedia {
        tl::functions::messages::SendMultiMedia::from_bytes(&request[4..]).unwrap()
    }

    fn singles(request: &tl::functions::messages::SendMultiMedia) -> Vec<&tl::types::InputSingleMedia> {
        request.multi_media.iter().map(|tl::enums::InputSingleMedia::Media(m)| m).collect()
    }

    /// Takes every file; albums get this for an answer.
    fn server(
        answer: impl Fn(&[u8]) -> Result<Vec<u8>, grammers_client::InvocationError> + Send + Sync + 'static,
    ) -> Arc<Link> {
        Arc::new(scripted(move |_, request| {
            if is_a::<tl::functions::upload::SaveFilePart>(request) {
                Ok(true.to_bytes())
            } else if is_a::<tl::functions::messages::UploadMedia>(request) {
                Ok(document_media(doc(44, "application/octet-stream", Vec::new())).to_bytes())
            } else {
                answer(request)
            }
        }))
    }

    fn numbers(request: &[u8]) -> Vec<(i64, i64)> {
        singles(&asked_for(request)).iter().zip(1..).map(|(m, size)| (m.random_id, size)).collect()
    }

    fn album(items: &[OutgoingMedia]) -> Outgoing {
        Outgoing::Album { items: items.to_vec() }
    }

    #[tokio::test]
    async fn two_real_pngs_become_one_photo_album() {
        use tl::functions::messages::{SendMultiMedia, UploadMedia};
        use tl::functions::upload::SaveFilePart;
        let (dir, host, telegram, mut items) = files("album-png", 2);
        for (index, file) in items.iter_mut().enumerate() {
            let path = dir.path().join(format!("{index}.png"));
            let color = image::Rgba([20u8, 80, index as u8 * 100, 255]);
            image::RgbaImage::from_pixel(40, 30, color).save(&path).unwrap();
            file.path = path.to_string_lossy().into_owned();
            file.kind = MediaKind::Image;
            file.mime = Some("image/png".into());
        }
        let link = Arc::new(scripted(|_, request| {
            if is_a::<SaveFilePart>(request) {
                return Ok(true.to_bytes());
            }
            if is_a::<UploadMedia>(request) {
                let upload = UploadMedia::from_bytes(&request[4..]).unwrap();
                assert!(matches!(upload.media, tl::enums::InputMedia::UploadedPhoto(_)));
                return Ok(photo_media(random_id(), vec![]).to_bytes());
            }
            assert!(is_a::<SendMultiMedia>(request));
            let sent = asked_for(request);
            let parts = singles(&sent);
            assert_eq!(parts.len(), 2);
            assert_ne!(parts[0].random_id, parts[1].random_id);
            assert!(parts.iter().all(|p| matches!(p.media, tl::enums::InputMedia::Photo(_))));
            assert_eq!((parts[0].message.as_str(), parts[1].message.as_str()), ("All of them", ""));
            Ok(arrived(&numbers(request), 12).to_bytes())
        }));
        telegram.shared().set_link(Some(link.clone()));
        let options = SendOptions::default();
        assert_eq!(telegram.send("5", &album(&items), &options).await.unwrap(), "12");
        assert_eq!(host.outcomes(), [("5".into(), "local-1".into(), Some("13".into()))]);
        let asked = link.asked();
        assert_eq!(asked.iter().filter(|r| is_a::<SendMultiMedia>(r)).count(), 1);
        assert_eq!(asked.iter().filter(|r| is_a::<SaveFilePart>(r)).count(), 2);
        assert_eq!(telegram.send("5", &album(&items), &options).await.unwrap(), "12");
        assert!(link.asked().is_empty());
    }

    #[tokio::test]
    async fn each_item_has_its_own_token() {
        let (_dir, _host, telegram, items) = files("album-tokens", 3);
        let link = server(|_| Err(rpc(400, "MEDIA_INVALID")));
        telegram.shared().set_link(Some(link.clone()));
        let options = SendOptions { silent: true, ..SendOptions::default() };
        let e = telegram.send("5", &album(&items), &options).await.unwrap_err();
        assert_eq!(e.downcast_ref::<SendFailed>().unwrap().code, fail::BAD_MEDIA);
        let sent = asked_for(link.asked().last().unwrap());
        let known = |n: usize| telegram.shared().store.known_token(&format!("local-{n}")).unwrap().unwrap();
        let sent_with: Vec<i64> = singles(&sent).iter().map(|m| m.random_id).collect();
        assert_eq!(sent_with, [known(0).random_id, known(1).random_id, known(2).random_id]);
        assert!(sent.silent && known(1).left && known(2).left && sent_with[0] != sent_with[1]);
        let words: Vec<_> = singles(&sent).iter().map(|m| m.message.clone()).collect();
        assert_eq!(words, ["All of them", "", ""]);
        assert!(singles(&sent).iter().all(|m| matches!(m.media, tl::enums::InputMedia::Document(_))));
        // The next try has the same ones and sends no file twice.
        assert!(telegram.send("5", &album(&items), &options).await.is_err());
        let asked = link.asked();
        assert!(!asked.iter().any(|r| is_a::<tl::functions::upload::SaveFilePart>(r)));
        assert_eq!(asked_for(asked.last().unwrap()), sent);
    }

    #[tokio::test]
    async fn the_first_id_is_returned_and_the_rest_reported() {
        let (_dir, host, telegram, items) = files("album-arrives", 3);
        let link = server(|request| Ok(arrived(&numbers(request), 12).to_bytes()));
        telegram.shared().set_link(Some(link.clone()));
        assert_eq!(telegram.send("5", &album(&items), &SendOptions::default()).await.unwrap(), "12");
        let told = |n: usize, id: &str| ("5".to_string(), format!("local-{n}"), Some(id.to_string()));
        assert_eq!(host.outcomes(), [told(1, "13"), told(2, "14")]);
        let shown = |id: &str| host.get_message("", "5", id).unwrap();
        for (n, id) in ["12", "13", "14"].into_iter().enumerate() {
            assert_eq!(shown(id).replaces, Some(format!("local-{n}")));
            assert_eq!(shown(id).album.as_deref(), Some("70"));
            assert!(matches!(shown(id).content, Content::Media(m) if m.path.as_ref() == Some(&items[n].path)));
        }
        // Asked again, nothing goes out.
        link.asked();
        assert_eq!(telegram.send("5", &album(&items), &SendOptions::default()).await.unwrap(), "12");
        assert!(link.asked().is_empty());
        assert_eq!(host.outcomes(), [told(1, "13"), told(2, "14")]);
    }

    #[tokio::test]
    async fn an_album_that_arrived_before_is_found_again() {
        let (_dir, host, telegram, items) = files("album-again", 2);
        let link = server(|request| {
            if is_a::<tl::functions::messages::SendMultiMedia>(request) {
                return Err(rpc(400, "RANDOM_ID_DUPLICATE"));
            }
            // The latest messages of the chat, which say what size they have.
            let tl::enums::Updates::Updates(all) = arrived(&[(0, 1), (0, 2)], 12) else { panic!() };
            let messages = all.updates.into_iter().filter_map(|u| match u {
                tl::enums::Update::NewMessage(u) => Some(match u.message {
                    tl::enums::Message::Message(m) => tl::types::Message { date: i32::MAX, ..m }.into(),
                    other => other,
                }),
                _ => None,
            });
            crate::tests::messages::found(messages.collect())
        });
        telegram.shared().set_link(Some(link));
        assert_eq!(telegram.send("5", &album(&items), &SendOptions::default()).await.unwrap(), "12");
        assert_eq!(host.outcomes(), [("5".to_string(), "local-1".to_string(), Some("13".to_string()))]);
    }

    #[tokio::test]
    async fn a_group_of_one_is_a_single_message() {
        let (dir, host, telegram, mut items) = files("album-single", 3);
        let voice = dir.path().join("a.ogg");
        std::fs::write(&voice, b"voice").unwrap();
        (items[2].kind, items[2].path) = (MediaKind::Voice, voice.to_string_lossy().into_owned());
        let link = server(|request| {
            if is_a::<tl::functions::messages::SendMultiMedia>(request) {
                assert!(asked_for(request).reply_to.is_some());
                return Ok(arrived(&numbers(request), 12).to_bytes());
            }
            assert!(is_a::<tl::functions::messages::SendMedia>(request));
            let single = tl::functions::messages::SendMedia::from_bytes(&request[4..]).unwrap();
            assert!(single.reply_to.is_none());
            Err(rpc(420, "SLOWMODE_WAIT_45"))
        });
        telegram.shared().set_link(Some(link.clone()));
        // The album went; what came behind it says apart that it did not.
        let options = SendOptions { reply_to: Some("8".into()), ..Default::default() };
        assert_eq!(telegram.send("5", &album(&items), &options).await.unwrap(), "12");
        let told: Vec<_> = host.outcomes().into_iter().map(|(_, name, id)| (name, id)).collect();
        assert_eq!(told, [("local-1".into(), Some("13".into())), ("local-2".into(), None)]);
        // Only what goes together is made a file of the server first.
        let asked = link.asked();
        let turned = asked.iter().filter(|r| is_a::<tl::functions::messages::UploadMedia>(r)).count();
        let raised = asked.iter().filter(|r| is_a::<tl::functions::upload::SaveFilePart>(r)).count();
        assert_eq!((turned, raised), (2, 3));
    }

    #[test]
    fn a_file_of_the_server_is_named_as_it_is() {
        let photo = known(&photo_media(5, Vec::new()), true).unwrap();
        let tl::enums::InputMedia::Photo(p) = photo else { panic!("{photo:?}") };
        assert!(p.spoiler && !p.live_photo && matches!(p.id, tl::enums::InputPhoto::Photo(p) if p.id == 5));
        assert!(known(&tl::enums::MessageMedia::Unsupported, false).is_none());
    }
}
