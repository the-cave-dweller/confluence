//! Offline fake account: a few chats that answer back. It exercises the whole
//! path from backend to screen without a network, for UI work and tests.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{Result, bail};
use async_trait::async_trait;
use confluence_convert::voice::{self, Inspection};
use confluence_core::backend::{Backend, BackendRef, HostRef, LoginContext, MediaGone, SendFailed};
use confluence_core::model::*;
use tokio::task::AbortHandle;

use crate::demo_calls::{self, Calls, Plot};
use crate::demo_packs::{self, Packs};
use crate::demo_people::{self as people, ME, People, STARGAZER};
use crate::hub::{Hub, lock, now_ms};
use crate::{links, rules};
use crate::samples::{self, Sample};
use crate::stickers;

/// The conversation with a file of each kind. Only there does the other side
/// say what it was sent, and do what it is told with `/voice` and `/played`.
const MEDIA: &str = "media";
/// What the ids of the voice notes that `/voice` brings begin with.
const RECORDED: &str = "demo-voice-";
/// Where the id of the last voice note sent to `MEDIA` is kept.
const LAST_NOTE: &str = "demo-last-voice-note";
/// Kept while the account is one that has to be linked again.
const SIGNED_OUT: &str = "demo-signed-out";
/// The commands that were heard before they were sent, one in each line.
const HEARD: &str = "demo-heard";
/// Kept while the account has stickers of its own on its network.
const HAS_STICKERS: &str = "demo-has-stickers";
/// Where the run of the service is kept in which it was last disconnected.
const PARTED: &str = "demo-parted";
/// Set once the message with a link was told, and its id.
const LINK: &str = "demo-link";
/// The stickers of its own: the name of the file, and the colour.
const STICKERS: [(&str, [u8; 3]); 2] = [("sticker-own-blue.webp", [98, 160, 234]), ("sticker-own-green.webp", [87, 227, 137])];
/// Where the time is kept at which the account got its conversations.
const START: &str = "demo-start";
const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;
/// Pages of older messages in each conversation: they end, so that "no more"
/// is seen too.
const PAGES: i64 = 3;
/// A photo that comes with the second page of older messages of `ana`, where
/// two messages answer it, and one that never comes, which a third answers.
const OLD: &str = "demo-old";
const LOST: &str = "demo-lost";
/// The conversation whose older messages never come.
const BROKEN: &str = "broken";
/// The conversation with the albums.
const PHOTOS: &str = "wa-photos";
/// The one of which only the number is known, and what it is once the network
/// has found out whose it is.
const NUMBER: &str = "wa-15550126";
const OTTO: &str = "wa-otto";
/// What the ids of the photos begin with that have a better copy, and those of
/// the pictures of the albums, after which comes their number.
const PLAIN: &str = "demo-plain-";
const VIEWED: &str = "demo-view-";
/// The two files of an album.
const FIRST_FILE: &str = "demo-files-1";
const SECOND_FILE: &str = "demo-files-2";

struct Demo {
    host: HostRef,
    account: String,
    next: AtomicU64,
    /// The report has failed to arrive once.
    failed: AtomicBool,
    calls: Arc<Calls>,
    people: People,
    packs: Packs,
    /// Its stickers are brought into the library.
    imports: AtomicBool,
    /// The state it says it is in, and who waits for a word to end that.
    state: Arc<Mutex<AccountState>>,
    listener: Mutex<Option<AbortHandle>>,
    /// The small pictures of an account that is being linked. They are made
    /// before it is, so that it has its conversations from the first moment.
    pictures: Option<(PathBuf, PathBuf)>,
}

/// A file that is being written, under a name that says so. Unless it is
/// finished it goes when this does.
struct Part {
    path: PathBuf,
    file: File,
}

impl Part {
    fn new(path: PathBuf) -> io::Result<Self> {
        Ok(Part { file: File::create(&path)?, path })
    }

    fn finish(mut self, path: &Path) -> io::Result<()> {
        std::fs::rename(&self.path, path)?;
        self.path = PathBuf::new();
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Every wait of the demo goes through here, in milliseconds. Tests have
/// shorter ones.
pub(crate) fn ms(count: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { count / 10 } else { count })
}

/// In how many steps a file of that size goes over the demo's network, and
/// how long each takes: a large one long enough to be watched, and stopped.
fn pace(size: u64) -> (usize, Duration) {
    if size > 1 << 20 { (samples::FILM_PARTS, ms(250)) } else { (4, ms(100)) }
}

/// Whole seconds, rounded.
fn seconds(duration_ms: u64) -> u64 {
    (duration_ms + 500) / 1000
}

pub async fn login(ctx: LoginContext, hub: Weak<Hub>) -> Result<BackendRef> {
    let (label, name) = if is_first(&ctx.account) { ("demo@localhost", "Demo") } else { ("second@localhost", "Second demo") };
    link(ctx, hub, label, name).await
}

/// Makes an account of this kind, once whoever links it did what it takes.
pub async fn link(ctx: LoginContext, hub: Weak<Hub>, label: &str, name: &str) -> Result<BackendRef> {
    ctx.working("Preparing the demo account");
    tokio::time::sleep(ms(300)).await;
    ctx.host.account_profile(&ctx.account, label, Some(name));
    let mut demo = Demo::new(ctx.host.clone(), hub, &ctx.account);
    demo.pictures = Some(demo.small_pictures().await?);
    Ok(Arc::new(demo))
}

pub async fn restore(host: HostRef, hub: Weak<Hub>, account: &str) -> Result<BackendRef> {
    Ok(Arc::new(Demo::new(host, hub, account)))
}

/// Any other demo account has conversations of its own.
fn is_first(account: &str) -> bool {
    account == "demo-1"
}

/// One that was linked as an account of another network.
fn is_of_a_network(account: &str) -> bool {
    !account.starts_with("demo-")
}

fn text(body: &str) -> Content {
    Content::Text { body: body.into() }
}

/// A conversation and what was said in it, with who said it: `""` for oneself.
struct Talk {
    chat: Chat,
    lines: Vec<(&'static str, Message)>,
}

fn talk(id: &str, name: &str, network: Option<&str>, kind: ChatKind, lines: &[(&'static str, &str)]) -> Talk {
    Talk {
        chat: Chat { id: id.into(), name: name.into(), network: network.map(str::to_string), kind, ..Default::default() },
        lines: lines.iter().map(|(who, body)| (*who, Message { content: text(body), ..Default::default() })).collect(),
    }
}

/// The conversations of the networks behind the first account. Together with
/// the others there is one of every kind that a list of them has to show.
fn of_the_networks() -> Vec<Talk> {
    use ChatKind::*;
    let mut marta = talk(
        "wa-marta",
        "Marta",
        Some("whatsapp"),
        Direct,
        &[("Marta", "Did you find the keys?"), ("", "Yes, they were in the car"), ("Marta", "Good! See you tomorrow then")],
    );
    marta.chat.pinned = true;
    let mut neighbours = talk(
        "wa-neighbours",
        "Neighbours",
        Some("whatsapp"),
        Group,
        &[
            ("Olga", "The lift is being repaired today"),
            ("Pavel", "Until when?"),
            ("Olga", "They say until four"),
            ("Ingrid", "Thank you for telling us"),
        ],
    );
    neighbours.chat.unread = 4;
    let mut stars = talk("tg-stargazers", "Stargazers", Some("telegram"), Group, &[("Bruno", "Clear skies tonight")]);
    (stars.chat.muted, stars.chat.unread) = (true, 5);
    stars.lines.extend(wide());
    let mut noor = talk(
        "sg-noor",
        "Noor",
        Some("signal"),
        Direct,
        &[("Noor", "The tickets are booked"), ("", "Perfect, thank you"), ("Noor", "Platform six, do not be late")],
    );
    noor.chat.unread = 1;
    let mut flat = talk(
        "tg-old-flat",
        "Old flat",
        Some("telegram"),
        Group,
        &[("Petra", "Who still has a key?"), ("", "I gave mine back in May"), ("Petra", "Then that was the last one")],
    );
    flat.chat.archived = true;
    vec![marta, neighbours, stars, noor, flat]
}

/// Messages that ask for more room than a phone has: whoever draws them must
/// break or shorten them.
fn wide() -> Vec<(&'static str, Message)> {
    let apk = Media {
        kind: MediaKind::File,
        mime: "application/vnd.android.package-archive".into(),
        file_name: Some("TelescopeTracker-2.14.0-Experimental-arm64.apk".into()),
        size: Some(26_109_542),
        ..Default::default()
    };
    let address = "https://downloads.observatory.example/archive/stargazers/long-exposure-pictures/ATTRIBUTION_AND_DATA_LICENSE.txt";
    let quoted = ReplyPreview {
        sender_name: STARGAZER.into(),
        text: "Bring a red lamp, a warm coat, something hot to drink and the tripod that does not shake in the wind".into(),
        ..Default::default()
    };
    let said = |id: &str, content| Message { id: id.into(), content, ..Default::default() };
    vec![
        ("Bruno", said("demo-wide-file", Content::Media(apk))),
        (STARGAZER, said("demo-wide-name", text(&quoted.text))),
        ("Bruno", said("demo-wide-address", text(&format!("The licence of the pictures is at {address}")))),
        ("", Message { reply_to: Some("demo-wide-name".into()), reply: Some(quoted), ..said("demo-wide-quote", text("I have two lamps")) }),
    ]
}

/// The conversations of any other demo account.
fn of_another_account() -> Vec<Talk> {
    use ChatKind::*;
    let mut office = talk(
        "office",
        "Office",
        None,
        Group,
        &[("Julia", "The meeting moves to ten"), ("Tomas", "Same room?"), ("Julia", "Same room")],
    );
    office.chat.unread = 2;
    let julia = talk("julia", "Julia", None, Direct, &[("Julia", "Could you look at the second page?"), ("", "On it")]);
    let climbing = talk(
        "wa-climbing",
        "Climbing",
        Some("whatsapp"),
        Group,
        &[("Nico", "Who comes on Thursday?"), ("", "Me"), ("Vera", "Me too, a little later")],
    );
    let recipes = talk("tg-recipes", "Recipes", Some("telegram"), Channel, &[("Recipes", "Lentil soup with lemon, in half an hour")]);
    let tomas = talk("sg-tomas", "Tomas", Some("signal"), Direct, &[("", "Happy birthday!"), ("Tomas", "Thank you 🎉")]);
    vec![office, julia, climbing, recipes, tomas]
}

/// The conversations that are only there for something that goes wrong.
fn of_what_fails() -> Vec<Talk> {
    let lines = [("Rosa", "I sent you everything last year"), ("", "I cannot find it any more"), ("Rosa", "Look further up")];
    vec![talk(BROKEN, "Rosa (nothing older loads)", None, ChatKind::Direct, &lines)]
}

/// The one that gets another address.
fn of_a_number() -> Talk {
    let lines = [
        ("+1 555 0126", "Good morning, is the bicycle still there?"),
        ("", "It is! Come and try it"),
        ("+1 555 0126", "On Friday, then. My name is Otto"),
    ];
    talk(NUMBER, "+1 555 0126", Some("whatsapp"), ChatKind::Direct, &lines)
}

/// Photos that come alone and together, given their small pictures: one that
/// has a better copy, an album of four and one of two with a word of somebody
/// else between them, and an album of files.
fn of_the_photos(plain: &Path, views: &[PathBuf]) -> Talk {
    let small = |path: &Path| Some(path.to_string_lossy().into_owned());
    let part = |id: String, album: Option<&str>, caption: Option<&str>, media| {
        let content = Content::Media(Media { caption: caption.map(str::to_string), ..media });
        Message { id, content, album: album.map(str::to_string), ..Default::default() }
    };
    let view = |n: usize, album, caption| {
        let media = Media { thumbnail: small(&views[n - 1]), ..Sample::View(n).described() };
        ("Olga", part(format!("{VIEWED}{n}"), Some(album), caption, media))
    };
    let first = Media { thumbnail: small(plain), ..Sample::SmallPhoto.described() };
    let file = |id: &str, sample: Sample| ("Olga", part(id.into(), Some("demo-files"), None, sample.described()));
    let mut lines = vec![("Olga", part(format!("{PLAIN}1"), None, Some("From the tower"), first))];
    lines.push(view(1, "demo-four", Some("The walk to the lake")));
    lines.extend((2..5).map(|n| view(n, "demo-four", None)));
    lines.push(("x", Message { id: "demo-between".into(), content: text("wow"), ..Default::default() }));
    lines.extend((5..7).map(|n| view(n, "demo-two", None)));
    lines.extend([file(FIRST_FILE, Sample::Packing), file(SECOND_FILE, Sample::Notes)]);
    Talk { lines, ..talk(PHOTOS, "Weekend photos", Some("whatsapp"), ChatKind::Group, &[]) }
}

/// The networks behind the account, as an account that has some tells of them.
fn bridges() -> Vec<BridgeState> {
    let bridge = |network: &str, name: &str| BridgeState {
        network: network.into(),
        connected: true,
        login: Some(format!("demo-{network}")),
        name: Some(name.into()),
        ..Default::default()
    };
    let detail = Some("The phone has been offline for 14 days".into());
    vec![
        bridge("whatsapp", "+1 555 0100"),
        bridge("telegram", "@demo"),
        BridgeState { connected: false, detail, ..bridge("signal", "+1 555 0100") },
    ]
}

impl Demo {
    fn new(host: HostRef, hub: Weak<Hub>, account: &str) -> Self {
        let calls = Calls::new(host.clone());
        let (next, failed) = (AtomicU64::new(1), AtomicBool::new(false));
        let imports = AtomicBool::new(host.settings().stickers.import);
        let people = People::new(host.clone(), account);
        let packs = Packs::new(host.clone(), hub, account);
        let (state, listener) = (Arc::new(Mutex::new(AccountState::Offline)), Mutex::default());
        Demo { host, account: account.to_string(), next, failed, calls, people, packs, imports, state, listener, pictures: None }
    }

    /// The small pictures of the photo and of the film.
    async fn small_pictures(&self) -> Result<(PathBuf, PathBuf)> {
        // They go with the last message that shows them.
        if let Some(pictures) = self.pictures.as_ref().filter(|(photo, clip)| photo.is_file() && clip.is_file()) {
            return Ok(pictures.clone());
        }
        let dir = self.host.media_dir(&self.account);
        tokio::task::spawn_blocking(move || samples::thumbnails(&dir)).await?
    }

    fn id(&self) -> String {
        format!("demo-{}-{}", now_ms(), self.next.fetch_add(1, Ordering::Relaxed))
    }

    fn message(&self, chat: &str, sender: &str, outgoing: bool, ts: Timestamp, content: Content) -> Message {
        Message {
            account: self.account.clone(),
            chat: chat.to_string(),
            id: self.id(),
            sender: if outgoing { ME.0.into() } else { sender.to_lowercase() },
            sender_name: if outgoing { ME.1.into() } else { sender.to_string() },
            outgoing,
            ts,
            content,
            reply_to: None,
            reactions: Vec::new(),
            status: if outgoing { Delivery::Read } else { Delivery::Sent },
            edited: false,
            played: false,
            error: None,
            mention: false,
            order: 0,
            replaces: None,
            ..Default::default()
        }
    }

    async fn seed(&self) -> Result<()> {
        let now = now_ms();
        self.host.save_secret(&self.account, START, &now.to_string());
        let minute = MINUTE;
        let (photo, _) = self.small_pictures().await?;
        // Two answers to one message of long ago, and one to a message that
        // will never be here.
        let quoted = |sender: &str, text: &str| ReplyPreview { sender_name: sender.into(), text: text.into(), ..Default::default() };
        let picture = ReplyPreview {
            kind: Some(MediaKind::Image),
            thumbnail: Some(photo.to_string_lossy().into_owned()),
            ..quoted("Ana", VIEW)
        };
        let answer = |id: &str, to: &str, quoted, message| Message {
            id: id.into(),
            reply_to: Some(to.into()),
            reply: Some(quoted),
            ..message
        };
        let chats = [
            ("ana", "Ana", ChatKind::Direct, 0),
            ("family", "Family", ChatKind::Group, 3),
            ("luis", "Luis", ChatKind::Direct, 0),
        ];
        for (id, name, kind, unread) in chats {
            self.people.tell(Chat { id: id.to_string(), name: name.to_string(), kind, unread, ..Chat::default() });
        }
        let voice = Content::Media(Sample::VoiceA.described());
        let sticker = Content::Media(Sample::Sticker.described());
        self.host.upsert_messages(vec![
            answer(
                "demo-quote-text",
                OLD,
                quoted("Ana", VIEW),
                self.message("ana", "Ana", true, now - 64 * minute, text("I would go back there today")),
            ),
            answer(
                "demo-quote-picture",
                OLD,
                picture,
                self.message("ana", "Ana", false, now - 62 * minute, text("You took this one, do you remember?")),
            ),
            answer(
                "demo-quote-lost",
                LOST,
                quoted("Demo", "The last train leaves at eleven"),
                self.message("ana", "Ana", false, now - 60 * minute, text("And that evening we missed it")),
            ),
            self.message("ana", "Ana", false, now - 50 * minute, text("Are you coming on Saturday?")),
            self.message("ana", "Ana", true, now - 48 * minute, text("Yes! What should I bring?")),
            self.message("ana", "Ana", false, now - 47 * minute, voice),
            self.message("ana", "Ana", false, now - 46 * minute, text("Listen to that when you can 🙂")),
            self.message("family", "Mum", false, now - 30 * minute, text("Dinner at eight")),
            self.message("family", "Carlos", false, now - 29 * minute, text("I'll be late, start without me")),
            self.message("family", "Mum", false, now - 28 * minute, Content::Notice { body: "Mum changed the group name".into() }),
            self.message("family", "Mum", false, now - 20 * minute, text("Who is bringing dessert?")),
            Message { id: "demo-sticker".into(), ..self.message("family", "Carlos", false, now - 19 * minute, sticker) },
            self.message("luis", "Luis", true, now - 300 * minute, text("Sent you the file")),
            self.message("luis", "Luis", false, now - 290 * minute, Content::Call { video: true, missed: true, duration_ms: None, result: None }),
        ]);
        Ok(())
    }

    /// Makes conversations that are not there, below those that are: each is
    /// older than all of them.
    fn add(&self, talks: Vec<Talk>, others: &[&str]) {
        let others = others.iter().filter_map(|chat| self.host.get_chat(&self.account, chat));
        let mut end = others.map(|chat| chat.last_ts).filter(|ts| *ts > 0).min().unwrap_or_else(now_ms) - 60 * MINUTE;
        for Talk { chat, lines } in talks {
            let start = end - lines.len() as i64 * MINUTE;
            let id = chat.id.clone();
            self.people.tell(chat);
            let (mut ts, mut album) = (start, None);
            let lines = lines.into_iter().map(|(who, line)| {
                // The parts of an album come one right after the other.
                ts += if line.album.is_some() && line.album == album { 1000 } else { MINUTE };
                album.clone_from(&line.album);
                let made = self.message(&id, who, who.is_empty(), ts, line.content);
                let id = if line.id.is_empty() { made.id } else { line.id };
                Message { id, reply_to: line.reply_to, reply: line.reply, album: line.album, ..made }
            });
            self.host.upsert_messages(lines.collect());
            end = start - 20 * MINUTE;
        }
    }

    /// Makes the conversation with the files. It is older than the others, and
    /// accounts linked before there was one get it too.
    async fn seed_media(&self) -> Result<()> {
        let name = "Media samples";
        let others = ["ana", "family", "luis"].into_iter().filter_map(|chat| self.host.get_chat(&self.account, chat));
        let start = others.map(|chat| chat.last_ts).filter(|ts| *ts > 0).min().unwrap_or_else(now_ms) - 3_600_000;
        let (photo, clip) = self.small_pictures().await?;
        let shown_by = |thumbnail: &Path, media| Media { thumbnail: Some(thumbnail.to_string_lossy().into_owned()), ..media };
        let caption = Some("Sunset from the roof".into());
        let gone = Media {
            kind: MediaKind::Image,
            mime: "image/jpeg".into(),
            size: Some(300_000),
            width: Some(1200),
            height: Some(900),
            ..Default::default()
        };
        let messages = [
            ("m-photo", Media { caption, ..shown_by(&photo, Sample::Photo.described()) }),
            ("m-voice-1", Sample::VoiceA.described()),
            ("m-voice-2", Sample::VoiceB.described()),
            ("m-video", shown_by(&clip, Sample::Clip.described())),
            ("m-song", Sample::Tone.described()),
            ("m-doc", Sample::Notes.described()),
            ("m-gone", gone),
            ("m-flaky", Sample::Report.described()),
            ("m-big", shown_by(&clip, Sample::Film.described())),
        ];
        self.people.tell(Chat { id: MEDIA.into(), name: name.into(), network: Some("whatsapp".into()), ..Chat::default() });
        let messages = messages.into_iter().zip(0..).map(|((id, media), n)| {
            Message { id: id.into(), ..self.message(MEDIA, name, false, start + n * 60_000, Content::Media(media)) }
        });
        self.host.upsert_messages(messages.collect());
        Ok(())
    }

    /// Tells a message with a link, whose page is made up as well. An account
    /// that was linked before there was one gets it too, once.
    fn add_link(&self) {
        if self.host.load_secret(&self.account, LINK).is_some_and(|told| !told.is_empty()) {
            return;
        }
        let Some(chat) = self.host.get_chat(&self.account, "luis").filter(|chat| chat.last_ts > 0) else { return };
        let body = format!("This is the place: {}", links::EXAMPLE);
        let told = self.message("luis", "Luis", false, chat.last_ts - 5 * MINUTE, text(&body));
        self.host.upsert_messages(vec![Message { id: LINK.into(), ..told }]);
        self.host.save_secret(&self.account, LINK, "told");
    }

    /// Makes the conversation with the albums, below all the others.
    async fn add_photos(&self) -> Result<()> {
        let (plain, _) = self.small_pictures().await?;
        let dir = self.host.media_dir(&self.account);
        let views = tokio::task::spawn_blocking(move || samples::view_thumbnails(&dir)).await??;
        let others = self.chats();
        let others: Vec<&str> = others.iter().map(String::as_str).filter(|chat| *chat != PHOTOS).collect();
        self.add(vec![of_the_photos(&plain, &views)], &others);
        Ok(())
    }

    /// The file behind a message, if the demo has it: it keeps no copy of what
    /// it was sent.
    fn sample_of(chat: &str, message: &Message, media: &Media) -> Option<Sample> {
        if message.outgoing {
            return None;
        }
        match (chat, message.id.as_str()) {
            (MEDIA, "m-photo") => Some(Sample::Photo),
            (MEDIA, "m-voice-1") => Some(Sample::VoiceA),
            (MEDIA, "m-voice-2") => Some(Sample::VoiceB),
            (MEDIA, "m-video") => Some(Sample::Clip),
            (MEDIA, "m-song") => Some(Sample::Tone),
            (MEDIA, "m-doc") => Some(Sample::Notes),
            (MEDIA, "m-flaky") => Some(Sample::Report),
            (MEDIA, "m-big") => Some(Sample::Film),
            (MEDIA, id) => id.starts_with(RECORDED).then_some(Sample::VoiceB),
            (_, OLD) => Some(Sample::Photo),
            (_, FIRST_FILE) => Some(Sample::Packing),
            (_, SECOND_FILE) => Some(Sample::Notes),
            (_, id) if id.starts_with(PLAIN) => {
                Some(if media.quality == MediaQuality::Standard { Sample::SmallPhoto } else { Sample::Photo })
            }
            (_, id) if id.starts_with(VIEWED) => {
                let n = id[VIEWED.len()..].chars().next()?.to_digit(10)? as usize;
                (1..=6).contains(&n).then_some(Sample::View(n))
            }
            _ => match media.kind {
                MediaKind::Voice => Some(Sample::VoiceA),
                MediaKind::Sticker => Some(Sample::Sticker),
                _ => None,
            },
        }
    }

    /// Brings a file step by step, as a network would. Whatever ends it before
    /// it is whole leaves nothing behind.
    async fn deliver(&self, message: &Message, sample: Sample) -> Result<PathBuf> {
        let dir = self.host.media_dir(&self.account);
        let (path, number) = (dir.join(sample.file_name()), self.next.fetch_add(1, Ordering::Relaxed));
        let bytes = tokio::task::spawn_blocking(move || sample.bytes()).await??;
        let total = sample.described().size.unwrap_or(bytes.len() as u64);
        let (steps, pause) = pace(total);
        let mut part = Part::new(dir.join(format!("{}-{number}.part", sample.file_name())))?;
        let mut done = 0;
        for step in 0..steps {
            tokio::time::sleep(pause).await;
            if sample == Sample::Report && step == steps / 2 && !self.failed.swap(true, Ordering::Relaxed) {
                bail!("Connection lost");
            }
            let bytes = sample.part(&bytes, step, steps);
            part.file.write_all(&bytes)?;
            done += bytes.len() as u64;
            self.host.transfer_progress(&self.account, &message.chat, &message.id, done, Some(total));
        }
        part.finish(&path)?;
        Ok(path)
    }

    /// Something happens in a conversation a moment later.
    fn later(&self, wait: u64, what: impl FnOnce(&HostRef) + Send + 'static) {
        let host = self.host.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ms(wait)).await;
            what(&host);
        });
    }

    /// The other side records a voice note and sends it.
    fn answer_with_voice(&self) {
        let (account, name) = (self.account.clone(), self.name_of(MEDIA));
        let note = Message {
            id: format!("{RECORDED}{}", self.id()),
            ..self.message(MEDIA, &name, false, 0, Content::Media(Sample::VoiceB.described()))
        };
        self.later(400, move |host| host.recording(&account, MEDIA, vec![name]));
        let account = self.account.clone();
        self.later(1900, move |host| {
            host.recording(&account, MEDIA, Vec::new());
            host.upsert_message(Message { ts: now_ms(), ..note }, true);
        });
    }

    /// Who writes in a conversation when it is asked for something.
    fn writer(&self, chat: &str) -> String {
        if chat == PHOTOS { "Olga".into() } else { self.name_of(chat) }
    }

    /// The better copy of a photo comes two seconds after it: under an id of
    /// its own, of which the network says that it is the same photo, and twice,
    /// as such things do. The photo is the last one of the conversation of which
    /// there is only the plain copy, or a new one.
    async fn send_better_copy(&self, chat: &str) -> Result<()> {
        let is_plain = |id: &str| {
            let there = self.host.get_message(&self.account, chat, id);
            there.is_some_and(|m| matches!(m.content, Content::Media(media) if media.quality == MediaQuality::Standard))
        };
        let photo = format!("{PLAIN}1");
        let photo = if is_plain(&photo) {
            photo
        } else {
            let (small, _) = self.small_pictures().await?;
            let thumbnail = Some(small.to_string_lossy().into_owned());
            let media = Media { thumbnail, caption: Some("Look".into()), ..Sample::SmallPhoto.described() };
            let made = self.message(chat, &self.writer(chat), false, now_ms(), Content::Media(media));
            let id = format!("{PLAIN}{}", made.id);
            self.host.upsert_message(Message { id: id.clone(), ..made }, true);
            id
        };
        let (account, chat) = (self.account.clone(), chat.to_string());
        self.later(2000, move |host| {
            let Some(plain) = host.get_message(&account, &chat, &photo) else { return };
            // The file that is here stays with it until the better one is.
            let Content::Media(Media { caption, thumbnail, path, .. }) = plain.content.clone() else { return };
            let better = Media { caption, thumbnail, path, quality: MediaQuality::Hd, ..Sample::Photo.described() };
            let copy = Message { id: format!("{photo}-hd"), content: Content::Media(better), ..plain };
            host.alias_message(&account, &chat, &copy.id, &photo);
            host.upsert_message(copy.clone(), true);
            host.upsert_message(copy, true);
        });
        Ok(())
    }

    /// An album whose parts come one after the other.
    async fn send_album(&self, chat: &str) -> Result<()> {
        let dir = self.host.media_dir(&self.account);
        let views = tokio::task::spawn_blocking(move || samples::view_thumbnails(&dir)).await??;
        let (album, writer) = (self.id(), self.writer(chat));
        for (n, wait) in [(3, 300), (1, 700), (5, 1100)] {
            let caption = (n == 1).then(|| "One, two, three".to_string());
            let thumbnail = Some(views[n - 1].to_string_lossy().into_owned());
            let media = Media { thumbnail, caption, ..Sample::View(n).described() };
            let made = self.message(chat, &writer, false, 0, Content::Media(media));
            let part = Message { id: format!("{VIEWED}{n}-{}", made.id), album: Some(album.clone()), ..made };
            self.later(wait, move |host| host.upsert_message(Message { ts: now_ms(), ..part }, true));
        }
        Ok(())
    }

    fn send_poll(&self, chat: &str) {
        let option = |id: &str, text: &str, votes| PollOption { id: id.into(), text: text.into(), votes: Some(votes), ..Default::default() };
        let options = vec![option("1", "On Saturday", 2), option("2", "On Sunday", 1)];
        let poll = Poll { question: "When do we go to the lake?".into(), options, voters: Some(3), ..Default::default() };
        let made = self.message(chat, &self.writer(chat), false, 0, Content::Poll(poll));
        self.later(300, move |host| host.upsert_message(Message { ts: now_ms(), ..made }, true));
    }

    /// The network finds out whose number it is, which gives the conversation
    /// another id. Its messages keep theirs.
    fn find_out_who(&self) {
        let Some(chat) = self.host.get_chat(&self.account, NUMBER) else { return };
        self.people.move_chat(NUMBER, OTTO);
        self.people.tell(Chat { id: OTTO.into(), name: "Otto".into(), replaces: Some(NUMBER.into()), ..chat });
        self.host.rename_chat(&self.account, NUMBER, OTTO, None);
    }

    fn name_of(&self, chat: &str) -> String {
        self.host.get_chat(&self.account, chat).map(|c| c.name).unwrap_or_else(|| chat.to_string())
    }

    /// A call with a conversation, before anything is known of how it goes.
    fn call_with(&self, chat: &str, video: bool) -> CallInfo {
        let (account, chat, peer_name) = (self.account.clone(), chat.to_string(), self.name_of(chat));
        CallInfo { id: self.id(), account, chat, peer_name, video, ..Default::default() }
    }

    /// Puts the account in another state a moment later.
    fn turns(&self, state: AccountState) {
        self.is_in(state.clone());
        let account = self.account.clone();
        self.later(300, move |host| host.account_state(&account, state));
    }

    /// Remembers in which state it is, and listens as long as nothing is sent.
    fn is_in(&self, state: AccountState) {
        let is_online = state == AccountState::Online;
        *lock(&self.state) = state;
        let listener = (!is_online).then(|| self.listen());
        if let Some(old) = std::mem::replace(&mut *lock(&self.listener), listener) {
            old.abort();
        }
    }

    /// Nothing leaves while the account is in such a state, and so `/online`
    /// would never arrive. Here the network sees that it was written, and so
    /// for the other commands that change the state.
    fn listen(&self) -> AbortHandle {
        let (host, account, chats, state) = (self.host.clone(), self.account.clone(), self.chats(), self.state.clone());
        let listener = tokio::spawn(async move {
            loop {
                tokio::time::sleep(ms(300)).await;
                if *lock(&state) == AccountState::Online {
                    return;
                }
                let heard = host.load_secret(&account, HEARD).unwrap_or_default();
                let waits = chats.iter().filter_map(|chat| host.get_chat(&account, chat));
                let waits = waits.filter(|c| c.last_outgoing && c.last_status == Delivery::Pending).map(|c| c.preview.trim().to_string());
                let asked = waits.filter(|line| !heard.lines().any(|known| known == line));
                let Some((line, wanted)) = asked.filter_map(|line| state_asked_for(&line).map(|state| (line, state))).next() else {
                    continue;
                };
                host.save_secret(&account, HEARD, &format!("{heard}{line}\n"));
                host.save_secret(&account, SIGNED_OUT, if wanted == AccountState::NeedsLogin { "1" } else { "" });
                *lock(&state) = wanted.clone();
                host.account_state(&account, wanted);
            }
        });
        listener.abort_handle()
    }

    /// Whether a command was heard before it was sent, which is said once.
    fn was_heard(&self, line: &str) -> bool {
        let heard = self.host.load_secret(&self.account, HEARD).unwrap_or_default();
        let mut lines: Vec<&str> = heard.lines().collect();
        let Some(at) = lines.iter().position(|known| *known == line) else { return false };
        lines.remove(at);
        self.host.save_secret(&self.account, HEARD, &lines.iter().map(|line| format!("{line}\n")).collect::<String>());
        true
    }

    /// The connection is lost for so many seconds.
    fn is_cut_off(&self, seconds: u64) {
        self.is_in(AccountState::Offline);
        self.host.account_state(&self.account, AccountState::Offline);
        let (account, state) = (self.account.clone(), self.state.clone());
        self.later(seconds * 1000, move |host| {
            // Not if it was disconnected, or put in another one, meanwhile.
            let mut state = lock(&state);
            if *state == AccountState::Offline {
                *state = AccountState::Online;
                drop(state);
                host.account_state(&account, AccountState::Online);
            }
        });
    }

    /// Fails when the words of a message ask for that: `/fail CODE`, `/wait N`
    /// and `/offline N`. The last two are for its first try alone.
    fn may_fail(&self, chat: &str, words: &str, local: Option<&str>) -> Result<()> {
        let failed = |code: &str, retry_at| {
            let code = people::FAILURES.iter().find(|known| **known == code).copied().unwrap_or(fail::UNCONFIRMED);
            Err(SendFailed { code, detail: Some(ASKED_TO_FAIL.into()), retry_at }.into())
        };
        let mut words = words.split_whitespace();
        let Some(command) = words.find(|word| matches!(*word, "/fail" | "/wait" | "/offline")) else { return Ok(()) };
        let given = words.next().unwrap_or_default();
        if command == "/fail" {
            return failed(given, None);
        }
        // Another message may be given the same id once that one is gone.
        let ours = local.and_then(|local| self.host.get_message(&self.account, chat, local));
        if !ours.is_some_and(|m| self.people.is_first_try(&format!("{} {}", m.id, m.ts))) {
            return Ok(());
        }
        let seconds = given.parse().unwrap_or(10);
        if command == "/offline" {
            self.is_cut_off(seconds);
            return failed(fail::OFFLINE, None);
        }
        failed(fail::SLOW_MODE, Some(now_ms() + ms(seconds * 1000).as_millis() as Timestamp))
    }

    /// Brings the stickers the account has on its network into the library,
    /// when it has any and they are wanted there. Nothing is looked at
    /// otherwise.
    fn bring_stickers(&self) {
        if !self.imports.load(Ordering::Relaxed) || self.host.load_secret(&self.account, HAS_STICKERS).is_none() {
            return;
        }
        let (host, account) = (self.host.clone(), self.account.clone());
        tokio::task::spawn_blocking(move || {
            let info = StickerInfo { pack: Some("Demo faces".into()), ..Default::default() };
            for (name, colour) in STICKERS {
                let file = host.media_dir(&account).join(name);
                match stickers::face(colour).and_then(|bytes| Ok(std::fs::write(&file, bytes)?)) {
                    Ok(()) => host.sync_sticker(&account, &file, info.clone()),
                    Err(e) => log::warn!("[demo] making a sticker: {e:#}"),
                }
            }
        });
    }

    /// The conversations an account has besides those that are made one by one.
    fn talks(&self) -> Vec<Talk> {
        match &self.account {
            account if is_first(account) => {
                of_the_networks().into_iter().chain(of_what_fails()).chain([of_a_number()]).collect()
            }
            account if is_of_a_network(account) => {
                of_another_account().into_iter().filter(|talk| talk.chat.network.is_none()).collect()
            }
            _ => of_another_account(),
        }
    }

    /// The chats an account may have.
    fn chats(&self) -> Vec<String> {
        let first = ["ana", "family", "luis", MEDIA, PHOTOS].into_iter().map(str::to_string);
        first.chain(self.talks().into_iter().map(|talk| talk.chat.id)).chain(self.people.made()).collect()
    }

    /// The network takes a mute away when its time has passed, unless the chat
    /// was muted otherwise meanwhile.
    fn unmute_at(&self, chat: &str, until: Timestamp) {
        let (host, account, chat) = (self.host.clone(), self.account.clone(), chat.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis((until - now_ms()).max(0) as u64)).await;
            if let Some(stored) = host.get_chat(&account, &chat).filter(|c| c.muted_until == Some(until)) {
                host.upsert_chat(Chat { muted: false, muted_until: None, ..stored });
            }
        });
    }

    /// Does what a text asks for that is a command, or answers as a contact
    /// would: typing first, then the same words.
    fn answer(&self, chat: &str, body: &str) {
        if let Some(state) = state_asked_for(body.trim()) {
            if !self.was_heard(body.trim()) && state != AccountState::Online {
                self.host.save_secret(&self.account, SIGNED_OUT, if state == AccountState::NeedsLogin { "1" } else { "" });
                self.turns(state);
            }
            return;
        }
        match body.trim() {
            "/stickers" => {
                self.host.save_secret(&self.account, HAS_STICKERS, "1");
                return self.bring_stickers();
            }
            "/packs" => return self.packs.show(),
            "/poll" => return self.send_poll(chat),
            "/rename" if chat == NUMBER => return self.find_out_who(),
            "/voice" if chat == MEDIA => return self.answer_with_voice(),
            "/played" if chat == MEDIA => {
                if let Some(note) = self.host.load_secret(&self.account, LAST_NOTE) {
                    let account = self.account.clone();
                    self.later(300, move |host| host.message_played(&account, MEDIA, &note));
                }
                return;
            }
            body => match demo_calls::asked_for(body) {
                Some((video, Plot::Rings)) => return self.calls.ring_back(self.call_with(chat, video)),
                Some((video, plot)) => return self.calls.begin(self.call_with(chat, video), plot),
                None => {}
            },
        }
        let (host, account, chat_id) = (self.host.clone(), self.account.clone(), chat.to_string());
        let name = self.name_of(chat);
        let reply = self.message(chat, &name, false, 0, text(&format!("You said: {body}")));
        tokio::spawn(async move {
            // Nobody answers in a chat that was left, blocked or deleted.
            let is_open = || host.get_chat(&account, &chat_id).is_some_and(|c| c.closed.is_none());
            tokio::time::sleep(ms(700)).await;
            if !is_open() {
                return;
            }
            host.typing(&account, &chat_id, vec![name]);
            tokio::time::sleep(ms(1500)).await;
            host.typing(&account, &chat_id, Vec::new());
            if !is_open() {
                return;
            }
            host.upsert_message(Message { ts: now_ms(), ..reply }, true);
        });
    }

    /// Takes a file step by step.
    async fn upload(&self, chat: &str, media: &OutgoingMedia) {
        let total = std::fs::metadata(&media.path).map(|about| about.len()).unwrap_or(0);
        if is_stuck(media) {
            if let Some(message) = &media.local_id {
                self.host.transfer_progress(&self.account, chat, message, total * 2 / 5, Some(total));
            }
            return std::future::pending().await;
        }
        let (steps, pause) = pace(total);
        for step in 0..=steps {
            if step > 0 {
                tokio::time::sleep(pause).await;
            }
            if let Some(message) = &media.local_id {
                let done = total * step as u64 / steps as u64;
                self.host.transfer_progress(&self.account, chat, message, done, Some(total));
            }
        }
        // It has all of it, and now it says so.
        tokio::time::sleep(ms(100)).await;
    }

    /// Takes several files as one, and tells of one after the other.
    async fn take_album(&self, chat: &str, items: &[OutgoingMedia], options: &SendOptions) -> Result<String> {
        for media in items {
            self.upload(chat, media).await;
        }
        let caption = items.iter().find_map(|media| media.caption.as_deref()).unwrap_or_default();
        self.may_fail(chat, caption, options.local_id.as_deref())?;
        let ids: Vec<String> = items.iter().map(|_| self.id()).collect();
        let Some(first) = ids.first().cloned() else { bail!("an album of nothing") };
        for (at, (media, id)) in items.iter().zip(ids).enumerate() {
            let ours = media.local_id.as_ref().and_then(|local| self.host.get_message(&self.account, chat, local));
            let Some(ours) = ours else { continue };
            let (replaces, album) = (Some(ours.id.clone()), Some(first.clone()));
            let told = Message { id, replaces, album, status: Delivery::Sent, reply_to: options.reply_to.clone(), ..ours };
            self.later(200 * at as u64, move |host| host.upsert_message(told, false));
        }
        Ok(first)
    }

    /// Looks at a file that was sent as `id`, and says what it is.
    async fn look_at(&self, media: &OutgoingMedia, id: &str) {
        if media.kind == MediaKind::Voice {
            self.host.save_secret(&self.account, LAST_NOTE, id);
        }
        if let Some(body) = seen(media).await {
            let notice = self.message(MEDIA, &self.name_of(MEDIA), false, 0, Content::Notice { body });
            self.later(300, move |host| host.upsert_message(Message { ts: now_ms(), ..notice }, false));
        }
    }
}

/// Whether a file never gets further than a part of the way.
fn is_stuck(media: &OutgoingMedia) -> bool {
    media.caption.as_deref().is_some_and(|caption| caption.trim() == "/stuck")
}

const ASKED_TO_FAIL: &str = "the demo was asked to fail";
/// What is told of the photo that comes with the older messages.
const VIEW: &str = "The view from our window, on the first morning";

/// What the other side says of a file it was sent, after looking at what
/// really arrived.
async fn seen(media: &OutgoingMedia) -> Option<String> {
    let path = PathBuf::from(&media.path);
    match media.kind {
        MediaKind::Voice => {
            let look = tokio::task::spawn_blocking(move || voice::inspect(&path)).await.ok()?;
            Some(match look {
                Ok(Inspection::Voice { duration_ms }) => {
                    let length = seconds(duration_ms.or(media.duration_ms).unwrap_or(0));
                    format!("Voice message received: Ogg/Opus mono, {length} s")
                }
                Ok(Inspection::Other { reason }) => format!("NOT a voice message: {reason}"),
                Err(e) => format!("NOT a voice message: {e}"),
            })
        }
        MediaKind::Audio => Some(format!("Audio received: {}", media.mime.as_deref().unwrap_or("no type"))),
        MediaKind::File => {
            Some(format!("File received: {}", path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default()))
        }
        _ => None,
    }
}

/// The state of the account that a text asks for.
fn state_asked_for(line: &str) -> Option<AccountState> {
    let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    match (command, rest.trim()) {
        ("/logout", "") => Some(AccountState::NeedsLogin),
        ("/online", "") => Some(AccountState::Online),
        ("/error", "") => Some(AccountState::Error { message: ASKED_TO_FAIL.into() }),
        ("/error", message) => Some(AccountState::Error { message: message.into() }),
        _ => None,
    }
}

#[async_trait]
impl Backend for Demo {
    async fn connect(&self) -> Result<()> {
        // It was connected a moment ago: the network takes its time, which can
        // be seen.
        if self.host.load_secret(&self.account, PARTED) == Some(std::process::id().to_string()) {
            self.host.account_state(&self.account, AccountState::Connecting);
            tokio::time::sleep(ms(1000)).await;
        }
        // Before it is said to be connected: whoever waits for that finds
        // the chats in place.
        let missing = |chat: &str| self.host.get_chat(&self.account, chat).is_none() && !self.people.is_gone(chat);
        let talks = self.talks().into_iter().filter(|talk| missing(&talk.chat.id)).collect();
        if is_first(&self.account) {
            if missing("ana") {
                self.seed().await?;
            }
            if missing(MEDIA) {
                self.seed_media().await?;
            }
            self.add(talks, &["ana", "family", "luis", MEDIA]);
            if missing(PHOTOS) {
                self.add_photos().await?;
            }
            self.add_link();
        } else {
            if self.host.load_secret(&self.account, START).is_none() {
                self.host.save_secret(&self.account, START, &now_ms().to_string());
            }
            self.add(talks, &[]);
        }
        for chat in self.chats() {
            // One of an account that was linked before says what it allows too.
            let _ = self.people.change(&chat, |_| {});
            if let Some(until) = self.host.get_chat(&self.account, &chat).filter(|c| !c.muted_here).and_then(|c| c.muted_until) {
                self.unmute_at(&chat, until);
            }
        }
        if !is_of_a_network(&self.account) {
            self.host.account_bridges(&self.account, bridges());
        }
        if self.host.load_secret(&self.account, SIGNED_OUT).is_some_and(|signed_out| !signed_out.is_empty()) {
            self.is_in(AccountState::NeedsLogin);
            self.host.account_state(&self.account, AccountState::NeedsLogin);
            return Ok(());
        }
        self.is_in(AccountState::Online);
        self.host.account_state(&self.account, AccountState::Online);
        self.bring_stickers();
        self.packs.tell_again();
        Ok(())
    }

    async fn fetch_pack(&self, pack: &str) -> Result<()> {
        self.packs.fetch(pack).await
    }

    async fn install_pack(&self, pack: &str, installed: bool) -> Result<()> {
        self.packs.install(pack, installed).await
    }

    async fn mirror_pack(&self, pack: &StickerPack, stickers: &[Sticker]) -> Result<String> {
        self.packs.mirror(pack, stickers).await
    }

    async fn unmirror_pack(&self, _remote: &str) -> Result<()> {
        self.packs.unmirror().await
    }

    async fn disconnect(&self) {
        self.calls.end_all("connection_lost");
        if let Some(listener) = lock(&self.listener).take() {
            listener.abort();
        }
        // Nothing that was to happen to this connection does.
        *lock(&self.state) = AccountState::Connecting;
        self.host.save_secret(&self.account, PARTED, &std::process::id().to_string());
        self.host.account_state(&self.account, AccountState::Offline);
    }

    async fn logout(&self) -> Result<()> {
        self.calls.end_all("hangup");
        Ok(())
    }

    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        let item = Outgoing::Text { body: body.into(), entities: Vec::new() };
        self.send(chat, &item, &SendOptions { reply_to: reply_to.map(str::to_string), ..Default::default() }).await
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        self.send(chat, &Outgoing::Media(media), &SendOptions::default()).await
    }

    async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        if let Some(closed) = self.host.get_chat(&self.account, chat).and_then(|c| c.closed) {
            tokio::time::sleep(ms(250)).await;
            return Err(people::refusal(&closed).into());
        }
        let words = match item {
            Outgoing::Text { body, .. } => {
                tokio::time::sleep(ms(250)).await;
                body.trim()
            }
            Outgoing::Media(media) => {
                self.upload(chat, media).await;
                media.caption.as_deref().unwrap_or_default().trim()
            }
            Outgoing::Album { items } => return self.take_album(chat, items, options).await,
            Outgoing::Sticker { .. } | Outgoing::Pack { .. } | Outgoing::Gif { .. } => bail!(rules::NOT_SERVED),
            _ => {
                tokio::time::sleep(ms(250)).await;
                ""
            }
        };
        self.may_fail(chat, words, options.local_id.as_deref())?;
        // The network tells of the message by itself, as it does to the other
        // devices of an account, and names the one that was sent.
        let id = match options.local_id.as_ref().filter(|_| words == "/fail-delivered") {
            Some(local) => format!("demo-{local}"),
            None => self.id(),
        };
        let local = options.local_id.as_ref().and_then(|local| self.host.get_message(&self.account, chat, local));
        let told = local.map(|ours| Message {
            id: id.clone(),
            replaces: Some(ours.id.clone()),
            ts: now_ms(),
            reply_to: options.reply_to.clone(),
            status: Delivery::Sent,
            ..ours
        });
        match (words, told) {
            ("/echo-first", Some(told)) => {
                self.host.upsert_message(told, false);
                tokio::time::sleep(ms(400)).await;
            }
            // Tried once more it is one that the network has, and says so.
            ("/fail-delivered", Some(told)) if self.people.is_first_try(&id) => {
                self.later(1000, move |host| host.upsert_message(told, false));
                bail!("the demo lost the answer of its network");
            }
            _ => {}
        }
        match item {
            Outgoing::Text { .. } if words == "/hd" => self.send_better_copy(chat).await?,
            Outgoing::Text { .. } if words == "/album" => self.send_album(chat).await?,
            Outgoing::Text { body, .. } => self.answer(chat, body),
            Outgoing::Media(media) if chat == MEDIA => self.look_at(media, &id).await,
            _ => {}
        }
        Ok(id)
    }

    /// Only what never arrives begins before its turn, so that it can be seen.
    async fn prepare(&self, chat: &str, media: &OutgoingMedia) -> Result<()> {
        if is_stuck(media) {
            self.upload(chat, media).await;
        }
        Ok(())
    }

    async fn edit_text(&self, chat: &str, message: &str, body: &str) -> Result<()> {
        self.edit_message(chat, message, body, None).await
    }

    async fn edit_message(&self, chat: &str, message: &str, body: &str, entities: Option<&[TextEntity]>) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        let Some(stored) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        let entities = entities.unwrap_or_default().to_vec();
        self.host.upsert_message(Message { content: text(body), entities, edited: true, ..stored }, false);
        Ok(())
    }

    async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        let Some(stored) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        let bare = Message { content: Content::Deleted, reply_to: None, reply: None, entities: Vec::new(), reactions: Vec::new(), ..stored };
        self.host.upsert_message(bare, false);
        Ok(())
    }

    fn features(&self) -> Features {
        Features {
            played: true,
            reply_media: true,
            edit: true,
            delete: true,
            recording: true,
            download_progress: true,
            upload_progress: true,
            mute: true,
            pin: true,
            archive: true,
            delete_chat: true,
            contacts: true,
            new_group: true,
            details: true,
            ..Features::default()
        }
    }

    fn caps(&self) -> Vec<String> {
        let mut caps = people::account_caps();
        caps.extend(demo_packs::caps(&self.account));
        caps
    }

    fn settings_changed(&self, settings: &Settings) {
        let imports = settings.stickers.import;
        if imports && !self.imports.swap(imports, Ordering::Relaxed) {
            self.bring_stickers();
            self.packs.tell_again();
        }
        self.imports.store(imports, Ordering::Relaxed);
    }

    async fn set_muted(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        let Some(stored) = self.host.get_chat(&self.account, chat) else { bail!("no such chat") };
        let muted_until = until.filter(|until| *until > 0);
        self.host.upsert_chat(Chat { muted: until.is_some(), muted_until, ..stored });
        if let Some(until) = muted_until {
            self.unmute_at(chat, until);
        }
        Ok(())
    }

    async fn set_pinned(&self, chat: &str, pinned: bool) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        self.people.change(chat, |c| c.pinned = pinned)
    }

    async fn set_archived(&self, chat: &str, archived: bool) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        self.people.change(chat, |c| c.archived = archived)
    }

    async fn set_unread(&self, chat: &str, unread: bool) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        self.people.change(chat, |c| c.marked_unread = unread)
    }

    async fn delete_chat(&self, chat: &str) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        self.people.delete(chat);
        Ok(())
    }

    async fn delete_chat_for_everyone(&self, chat: &str) -> Result<()> {
        self.delete_chat(chat).await
    }

    async fn clear_chat(&self, chat: &str, _for_everyone: bool, _keep_starred: bool) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        self.people.clear(chat);
        Ok(())
    }

    async fn leave_chat(&self, chat: &str, delete: bool) -> Result<()> {
        if delete {
            return self.delete_chat(chat).await;
        }
        tokio::time::sleep(ms(250)).await;
        self.people.leave(chat)
    }

    async fn set_blocked(&self, user: &str, blocked: bool) -> Result<()> {
        tokio::time::sleep(ms(250)).await;
        self.people.block(user, blocked);
        Ok(())
    }

    async fn report(&self, chat: &str, _messages: &[String], option: Option<&str>, text: Option<&str>) -> Result<ReportStep> {
        tokio::time::sleep(ms(250)).await;
        self.people.report(chat, option, text)
    }

    async fn set_draft(&self, _chat: &str, _text: Option<&str>) -> Result<()> {
        tokio::time::sleep(ms(100)).await;
        Ok(())
    }

    async fn contacts(&self, query: Option<&str>) -> Result<Vec<Contact>> {
        tokio::time::sleep(ms(100)).await;
        Ok(self.people.contacts(query))
    }

    async fn start_chat(&self, contact: &str) -> Result<String> {
        tokio::time::sleep(ms(250)).await;
        self.people.start_chat(contact)
    }

    async fn create_group(&self, name: &str, members: &[String]) -> Result<String> {
        tokio::time::sleep(ms(400)).await;
        Ok(self.people.create_group(name, members))
    }

    async fn chat_details(&self, chat: &str) -> Result<ChatDetails> {
        tokio::time::sleep(ms(150)).await;
        self.people.details(chat)
    }

    async fn administer(&self, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        tokio::time::sleep(ms(600)).await;
        self.people.administer(chat, action)
    }

    async fn mark_played(&self, _chat: &str, _message: &str) -> Result<()> {
        Ok(())
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let Some(mut m) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        m.reactions.retain(|r| !r.mine);
        if !emoji.is_empty() {
            m.reactions.push(Reaction { emoji: emoji.to_string(), count: 1, mine: true, ..Default::default() });
        }
        self.host.upsert_message(m, false);
        Ok(())
    }

    async fn mark_read(&self, _chat: &str) -> Result<()> {
        Ok(())
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        if chat == BROKEN {
            tokio::time::sleep(ms(500)).await;
            bail!("Connection lost");
        }
        if !self.people.has_older(chat) {
            return Ok(false);
        }
        // Each conversation has its own pages, and what is stored of them says
        // which is next.
        let id = |page: i64, i: i64| format!("demo-older-{page}-{i}");
        let Some(page) = (1..=PAGES).find(|page| self.host.get_message(&self.account, chat, &id(*page, 0)).is_none()) else {
            return Ok(false);
        };
        let name = self.name_of(chat);
        let start = self.host.load_secret(&self.account, START).and_then(|start| start.parse().ok()).unwrap_or_else(now_ms);
        let base = start - DAY * page;
        let count = limit.clamp(1, 20) as i64;
        let mut batch: Vec<_> = (0..count)
            .map(|i| {
                let content = text(&format!("Older message {}", i + 1));
                Message { id: id(page, i), ..self.message(chat, &name, i % 3 == 0, base - i * MINUTE, content) }
            })
            .collect();
        if chat == "ana" && page == 2 && is_first(&self.account) {
            let (small, _) = self.small_pictures().await?;
            let thumbnail = Some(small.to_string_lossy().into_owned());
            let photo = Media { caption: Some(VIEW.into()), thumbnail, ..Sample::Photo.described() };
            // Between two others, in the middle of the page.
            let ts = base - count / 2 * MINUTE - MINUTE / 2;
            batch.push(Message { id: OLD.into(), ..self.message(chat, &name, false, ts, Content::Media(photo)) });
        }
        self.host.upsert_messages(batch);
        Ok(true)
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        let Some(stored) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        let Content::Media(media) = &stored.content else { bail!("nothing to download") };
        let Some(sample) = Demo::sample_of(chat, &stored, media) else {
            tokio::time::sleep(ms(100)).await;
            return Err(MediaGone.into());
        };
        let path = self.deliver(&stored, sample).await?.to_string_lossy().into_owned();
        // As it is by now: it may have changed on the way.
        let Some(mut stored) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        if let Content::Media(media) = &mut stored.content {
            media.path = Some(path.clone());
        }
        self.host.upsert_message(stored, false);
        Ok(path)
    }

    async fn call(&self, action: CallAction) -> Result<Option<String>> {
        match action {
            CallAction::Start { chat, video } => {
                let call = self.call_with(&chat, video);
                let id = call.id.clone();
                self.calls.begin(call, Plot::Answered);
                return Ok(Some(id));
            }
            CallAction::Accept { call } => self.calls.accept(&call),
            CallAction::Reject { call } => self.calls.end(&call, "declined"),
            CallAction::Hangup { call } => self.calls.end(&call, "hangup"),
            CallAction::Mute { call, muted } => self.calls.mute(&call, muted),
            CallAction::Camera { call, enabled } => self.calls.camera(&call, enabled),
            _ => bail!("not supported here"),
        }
        Ok(None)
    }
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
pub(crate) mod tests {
    use confluence_core::backend::Host;
    use confluence_core::ipc::{Event, Reply, Request};
    use tokio::sync::broadcast;

    use super::*;
    use crate::hub::tests::{hub, login, set, told, until};
    use crate::hub::{Hub, lock};
    use crate::stickers::tests::{ENV, Folder};

    const ACCOUNT: &str = "demo-1";

    /// The demo account, connected to a hub that has nothing else.
    async fn demo(name: &str) -> (Arc<Hub>, BackendRef, Folder) {
        let (hub, dir) = hub(name);
        crate::hub::tests::set(&hub, serde_json::json!({"accounts":{"whatsapp":"matrix"}})).await.unwrap();
        let backend = restore(hub.clone(), Arc::downgrade(&hub), ACCOUNT).await.unwrap();
        backend.connect().await.unwrap();
        (hub, backend, dir)
    }

    fn stored(hub: &Hub, id: &str) -> Message {
        hub.get_message(ACCOUNT, MEDIA, id).expect(id)
    }

    fn media(hub: &Hub, id: &str) -> Media {
        let Content::Media(media) = stored(hub, id).content else { panic!("{id}") };
        media
    }

    /// The names in the account's folder, but for the small pictures of the
    /// albums.
    fn files(hub: &Hub) -> Vec<String> {
        let dir = std::fs::read_dir(hub.media_dir(ACCOUNT)).unwrap();
        let mut names: Vec<_> = dir.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.retain(|name| !name.starts_with("thumb-view-"));
        names.sort();
        names
    }

    /// The first notice that arrives in the conversation.
    async fn notice(events: &mut broadcast::Receiver<Event>) -> String {
        let look = async {
            loop {
                let Event::Messages { messages, .. } = events.recv().await.unwrap() else { continue };
                for message in messages {
                    if let Content::Notice { body } = message.content {
                        return body;
                    }
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), look).await.expect("a notice")
    }

    #[tokio::test]
    async fn media_chat_is_seeded_when_missing() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-seed").await;
        let list = async || {
            let Reply::Chats { chats, .. } = hub.handle(Request::ListChats { account: None }).await else { panic!() };
            chats.into_iter().map(|c| c.id).collect::<Vec<_>>()
        };
        // The ones of the networks come after the ones there always were.
        let networks = ["wa-marta", "wa-neighbours", "tg-stargazers", "sg-noor", "tg-old-flat"];
        let expected = [&["family", "ana", "luis", MEDIA], &networks[..], &[BROKEN, NUMBER, PHOTOS]].concat();
        assert_eq!(list().await, expected);
        let chat = hub.get_chat(ACCOUNT, MEDIA).unwrap();
        assert_eq!((chat.name.as_str(), chat.kind, chat.network.as_deref()), ("Media samples", ChatKind::Direct, Some("whatsapp")));
        let ids = ["m-photo", "m-voice-1", "m-voice-2", "m-video", "m-song", "m-doc", "m-gone", "m-flaky", "m-big"];
        let messages = async || {
            let request = Request::GetMessages { account: ACCOUNT.into(), chat: MEDIA.into(), before: None, limit: 100 };
            let Reply::Messages { messages, .. } = hub.handle(request).await else { panic!() };
            messages
        };
        let seeded = messages().await;
        assert_eq!(seeded.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ids);
        assert!(seeded.iter().all(|m| !m.outgoing && !m.played));
        use MediaKind::*;
        for (id, kind) in ids.into_iter().zip([Image, Voice, Voice, Video, Audio, File, Image, File, Video]) {
            let media = media(&hub, id);
            assert!(media.kind == kind && media.path.is_none() && media.size.is_some(), "{media:?}");
            assert_eq!(media.thumbnail.is_some(), ["m-photo", "m-video", "m-big"].contains(&id), "{media:?}");
        }
        assert_eq!(media(&hub, "m-photo").caption.as_deref(), Some("Sunset from the roof"));

        // An account linked before there was such a conversation gets it, and
        // nothing else a second time.
        hub.message_played(ACCOUNT, MEDIA, "m-voice-1");
        backend.connect().await.unwrap();
        assert!(stored(&hub, "m-voice-1").played);
        for chat in &expected[3..] {
            hub.remove_chat(ACCOUNT, chat);
        }
        let before = hub.get_chat(ACCOUNT, "ana").unwrap();
        backend.connect().await.unwrap();
        assert_eq!(list().await, expected);
        assert_eq!(messages().await.len(), ids.len());
        assert_eq!(hub.get_chat(ACCOUNT, "ana").unwrap(), before);
        // So it is with the message that has a link, which is not the last one.
        let of_luis = || lock(&hub.store).messages(ACCOUNT, "luis", None, 100).unwrap().0;
        let with_link = of_luis();
        assert_eq!((with_link[1].id.as_str(), with_link.len()), (LINK, 3));
        assert!(matches!(&with_link[1].content, Content::Text { body, .. } if body.ends_with(links::EXAMPLE)));
        lock(&hub.store).delete_message(ACCOUNT, "luis", LINK).unwrap();
        backend.connect().await.unwrap();
        assert_eq!(of_luis().len(), 2);
        hub.save_secret(ACCOUNT, LINK, "");
        backend.connect().await.unwrap();
        assert_eq!(of_luis(), with_link);
    }

    #[tokio::test]
    async fn gone_sample_returns_media_gone() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-gone").await;
        let error = backend.fetch_media(MEDIA, "m-gone").await.unwrap_err();
        assert!(error.downcast_ref::<MediaGone>().is_some(), "{error:#}");
        // The same for what the demo was sent.
        let mine = Message { outgoing: true, id: "mine".into(), ..stored(&hub, "m-voice-1") };
        hub.upsert_message(mine, false);
        let error = backend.fetch_media(MEDIA, "mine").await.unwrap_err();
        assert!(error.downcast_ref::<MediaGone>().is_some(), "{error:#}");
    }

    #[tokio::test]
    async fn flaky_sample_fails_once() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-flaky").await;
        assert_eq!(backend.fetch_media(MEDIA, "m-flaky").await.unwrap_err().to_string(), "Connection lost");
        assert_eq!(files(&hub), ["thumb-clip.jpg", "thumb-photo.jpg"]);
        for _ in 0..2 {
            let path = backend.fetch_media(MEDIA, "m-flaky").await.unwrap();
            assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF"));
            assert_eq!(media(&hub, "m-flaky").path, Some(path));
        }
    }

    #[tokio::test]
    async fn every_sample_arrives_and_there_is_one_copy_of_it() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-files").await;
        for _ in 0..2 {
            for id in ["m-photo", "m-voice-1", "m-voice-2", "m-video", "m-song", "m-doc"] {
                let path = backend.fetch_media(MEDIA, id).await.unwrap();
                assert_eq!(std::fs::metadata(&path).unwrap().len(), media(&hub, id).size.unwrap(), "{id}");
                assert_eq!(media(&hub, id).path, Some(path));
            }
            let fetched = ["Notes.txt", "Tone.wav", "clip.webm", "photo.jpg"];
            let rest = ["thumb-clip.jpg", "thumb-photo.jpg", "voice-a.ogg", "voice-b.ogg"];
            assert_eq!(files(&hub), [fetched, rest].concat());
        }
        // The voice note and the sticker of the other conversations come too.
        let Reply::Messages { messages, .. } =
            hub.handle(Request::GetMessages { account: ACCOUNT.into(), chat: "ana".into(), before: None, limit: 100 }).await
        else {
            panic!()
        };
        let note = messages.iter().find(|m| matches!(m.content, Content::Media(_))).unwrap();
        assert!(backend.fetch_media("ana", &note.id).await.unwrap().ends_with("voice-a.ogg"));
        assert!(backend.fetch_media("family", "demo-sticker").await.unwrap().ends_with("sticker.webp"));
    }

    #[tokio::test]
    async fn a_download_that_is_dropped_leaves_nothing() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-dropped").await;
        let work = tokio::spawn(async move { backend.fetch_media(MEDIA, "m-big").await });
        until("some of the film", || files(&hub).iter().any(|name| name.ends_with(".part"))).await;
        work.abort();
        let _ = work.await;
        assert_eq!(files(&hub), ["thumb-clip.jpg", "thumb-photo.jpg"]);
    }

    #[tokio::test]
    async fn the_other_side_says_what_it_was_sent() {
        let _guard = lock(&ENV);
        let (hub, backend, dir) = demo("demo-seen").await;
        let mut events = hub.subscribe();
        let file = |name: &str, bytes: &[u8], kind| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            OutgoingMedia { kind, path: path.to_string_lossy().into_owned(), mime: Some("audio/mpeg".into()), ..Default::default() }
        };
        let voice = Sample::VoiceA.bytes().unwrap();
        for (media, answer) in [
            (file("a.ogg", &voice, MediaKind::Voice), "Voice message received: Ogg/Opus mono, 7 s"),
            (file("Tone.wav", &samples::tone(), MediaKind::Voice), "NOT a voice message: not an Ogg file"),
            (file("song.mp3", b"ID3", MediaKind::Audio), "Audio received: audio/mpeg"),
            (file("Tone.wav", &samples::tone(), MediaKind::File), "File received: Tone.wav"),
        ] {
            backend.send_media(MEDIA, media).await.unwrap();
            assert_eq!(notice(&mut events).await, answer);
        }
        // Not in the other conversations.
        backend.send_media("ana", file("a.ogg", &voice, MediaKind::Voice)).await.unwrap();
        tokio::time::sleep(ms(2000)).await;
        assert!(told(&mut events, |e| matches!(e, Event::Messages { .. }).then_some(())).is_empty());
    }

    #[tokio::test]
    async fn the_other_side_records_and_listens_when_it_is_told_to() {
        let _guard = lock(&ENV);
        let (hub, backend, dir) = demo("demo-commands").await;
        let mut events = hub.subscribe();
        backend.send_text(MEDIA, "/voice", None).await.unwrap();
        let arrived = || {
            let page = lock(&hub.store).messages(ACCOUNT, MEDIA, None, 1).unwrap().0;
            page.into_iter().find(|m| m.id.starts_with(RECORDED))
        };
        until("the voice note", || arrived().is_some()).await;
        let note = arrived().unwrap();
        assert!(!note.outgoing && !note.played);
        assert!(backend.fetch_media(MEDIA, &note.id).await.unwrap().ends_with("voice-b.ogg"));

        let path = dir.join("mine.ogg");
        std::fs::write(&path, Sample::VoiceB.bytes().unwrap()).unwrap();
        let mine = OutgoingMedia { kind: MediaKind::Voice, path: path.to_string_lossy().into_owned(), ..Default::default() };
        let mut ids = Vec::new();
        for _ in 0..2 {
            let id = backend.send_media(MEDIA, mine.clone()).await.unwrap();
            hub.upsert_message(Message { outgoing: true, id: id.clone(), ts: now_ms(), ..stored(&hub, "m-voice-2") }, false);
            ids.push(id);
        }
        backend.send_text(MEDIA, "/played", None).await.unwrap();
        until("the note to be listened to", || stored(&hub, &ids[1]).played).await;
        assert!(!stored(&hub, &ids[0]).played);

        // Anywhere else they are words like any other.
        told(&mut events, Some);
        backend.send_text("ana", "/played", None).await.unwrap();
        until("the echo", || hub.get_chat(ACCOUNT, "ana").unwrap().preview == "You said: /played").await;
    }

    #[tokio::test]
    async fn the_conversations_of_the_networks_are_of_every_kind() {
        let _guard = lock(&ENV);
        let (hub, _backend, _dir) = demo("demo-networks").await;
        let chats = lock(&hub.store).chats(Some(ACCOUNT)).unwrap();
        let of = |network: Option<&str>| chats.iter().filter(|c| c.network.as_deref() == network).count();
        assert_eq!([None, Some("whatsapp"), Some("telegram"), Some("signal")].map(of), [4, 5, 2, 1]);
        let chat = |id: &str| chats.iter().find(|c| c.id == id).unwrap();
        assert!(chat("wa-marta").pinned && chat("tg-stargazers").muted && chat("tg-old-flat").archived);
        assert_eq!(chats.iter().map(|c| [c.pinned, c.muted, c.archived].iter().filter(|is| **is).count()).sum::<usize>(), 3);
        let group = chat("wa-neighbours");
        assert_eq!((group.kind, group.unread, group.preview.as_str()), (ChatKind::Group, 4, "Ingrid: Thank you for telling us"));

        // What asks for more room than there is.
        let wide = |id: &str| hub.get_message(ACCOUNT, "tg-stargazers", id).unwrap();
        let longest_word = |text: &str| text.split_whitespace().map(|word| word.chars().count()).max().unwrap();
        let Content::Media(file) = wide("demo-wide-file").content else { panic!() };
        assert!(longest_word(file.file_name.as_deref().unwrap()) > 40);
        assert!(wide("demo-wide-name").sender_name.chars().count() > 60);
        let Content::Text { body } = wide("demo-wide-address").content else { panic!() };
        assert!(longest_word(&body) > 100);
        let quote = wide("demo-wide-quote");
        assert!(quote.outgoing && quote.reply_to.as_deref() == Some("demo-wide-name") && quote.reply.unwrap().text.len() > 90);
    }

    fn ids(hub: &Hub, chat: &str) -> Vec<String> {
        lock(&hub.store).messages(ACCOUNT, chat, None, 500).unwrap().0.into_iter().map(|m| m.id).collect()
    }

    #[tokio::test]
    async fn the_albums_of_the_demo_stand_apart() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-albums").await;
        let messages = lock(&hub.store).messages(ACCOUNT, PHOTOS, None, 500).unwrap().0;
        let albums: Vec<_> = messages.iter().map(|m| (m.sender_name.as_str(), m.album.as_deref().unwrap_or("-"))).collect();
        let (four, two, files) = (("Olga", "demo-four"), ("Olga", "demo-two"), ("Olga", "demo-files"));
        assert_eq!(albums, [("Olga", "-"), four, four, four, four, ("x", "-"), two, two, files, files]);
        assert!(messages.windows(2).all(|pair| pair[0].ts < pair[1].ts));
        // Every file is there, and is what its message says.
        for m in &messages {
            let Content::Media(media) = &m.content else { continue };
            let path = backend.fetch_media(PHOTOS, &m.id).await.unwrap();
            assert_eq!(Some(std::fs::metadata(&path).unwrap().len()), media.size, "{}", m.id);
            assert_eq!(media.thumbnail.is_some(), media.kind == MediaKind::Image);
        }
    }

    #[tokio::test]
    async fn a_better_copy_takes_the_place_of_a_photo() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-hd").await;
        let plain = format!("{PLAIN}1");
        let photo = |id: &str| match hub.get_message(ACCOUNT, PHOTOS, id).unwrap().content {
            Content::Media(media) => media,
            other => panic!("{other:?}"),
        };
        let small = backend.fetch_media(PHOTOS, &plain).await.unwrap();
        let before = ids(&hub, PHOTOS);
        backend.send_text(PHOTOS, "/hd", None).await.unwrap();
        until("the better copy", || photo(&plain).quality == MediaQuality::Hd).await;
        assert_eq!(ids(&hub, PHOTOS), before);
        assert_eq!((photo(&plain).caption.as_deref(), photo(&plain).width), (Some("From the tower"), Some(1280)));
        // The plain one is shown until the other is here.
        assert!(photo(&plain).path.as_ref() == Some(&small) && Path::new(&small).exists());
        assert!(backend.fetch_media(PHOTOS, &plain).await.unwrap().ends_with("photo.jpg"));
        until("the plain one to go", || !Path::new(&small).exists()).await;
        // The next time there is no plain one, so one comes first.
        backend.send_text("ana", "/hd", None).await.unwrap();
        let newest = || lock(&hub.store).newest_message(ACCOUNT, "ana").unwrap().unwrap();
        let first = newest();
        assert!(first.id.starts_with(PLAIN) && first.sender_name == "Ana");
        until("its better copy", || newest().content != first.content).await;
        assert_eq!(newest().id, first.id);
    }

    #[tokio::test]
    async fn an_album_and_a_poll_come_when_they_are_asked_for() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-album").await;
        let before = ids(&hub, PHOTOS).len();
        backend.send_text(PHOTOS, "/album", None).await.unwrap();
        until("the parts", || ids(&hub, PHOTOS).len() == before + 3).await;
        let newest = lock(&hub.store).newest_message(ACCOUNT, PHOTOS).unwrap().unwrap();
        assert_eq!(lock(&hub.store).album(ACCOUNT, PHOTOS, newest.album.as_deref().unwrap()).unwrap().len(), 3);
        assert_eq!(hub.get_chat(ACCOUNT, PHOTOS).unwrap().preview, "Olga: 📷 One, two, three");
        assert!(backend.fetch_media(PHOTOS, &newest.id).await.unwrap().ends_with("view-5.jpg"));
        backend.send_text(PHOTOS, "/poll", None).await.unwrap();
        let line = || hub.get_chat(ACCOUNT, PHOTOS).unwrap().preview;
        until("the poll", || line() == "Olga: Poll: When do we go to the lake?").await;
    }

    #[tokio::test]
    async fn a_number_turns_out_to_be_somebody() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-rename").await;
        let before = ids(&hub, NUMBER);
        let count = || lock(&hub.store).chats(Some(ACCOUNT)).unwrap().len();
        let chats = count();
        backend.send_text(NUMBER, "/rename", None).await.unwrap();
        for _ in 0..2 {
            assert!(hub.get_chat(ACCOUNT, NUMBER).is_none());
            let otto = hub.get_chat(ACCOUNT, OTTO).unwrap();
            assert_eq!((otto.name.as_str(), otto.last_ts > 0, count()), ("Otto", true, chats));
            assert_eq!(ids(&hub, OTTO), before);
            // Nor does it come back with the next connection.
            backend.connect().await.unwrap();
        }
        // There it is a word like any other.
        backend.send_text(OTTO, "/rename", None).await.unwrap();
        until("the echo", || hub.get_chat(ACCOUNT, OTTO).unwrap().preview == "You said: /rename").await;
    }

    #[tokio::test]
    async fn demo_pages_are_counted_per_chat() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-pages").await;
        let count = |chat: &str| lock(&hub.store).messages(ACCOUNT, chat, None, 500).unwrap().0.len();
        let old = || hub.get_message(ACCOUNT, "ana", OLD);
        // The answers are there, and what they answer is not.
        let answer = |id: &str| hub.get_message(ACCOUNT, "ana", id).unwrap();
        let (text, picture, lost) = (answer("demo-quote-text"), answer("demo-quote-picture"), answer("demo-quote-lost"));
        assert_eq!([&text, &picture, &lost].map(|m| m.reply_to.as_deref()), [Some(OLD), Some(OLD), Some(LOST)]);
        let quoted = text.reply.unwrap();
        assert!(quoted.text == VIEW && quoted.sender_name == "Ana" && quoted.kind.is_none() && quoted.thumbnail.is_none());
        let quoted = picture.reply.unwrap();
        assert!(quoted.kind == Some(MediaKind::Image) && Path::new(&quoted.thumbnail.unwrap()).is_file());

        // Another conversation does not use up the pages of this one.
        for chat in ["luis", "ana", "luis"] {
            assert!(backend.load_older(chat, 50).await.unwrap());
        }
        let before = count("ana");
        assert!(old().is_none());
        assert!(backend.load_older("ana", 50).await.unwrap());
        assert_eq!((count("ana"), count("luis")), (before + 21, 43));
        let there = old().unwrap();
        let Content::Media(photo) = &there.content else { panic!() };
        assert_eq!((photo.kind, photo.caption.as_deref(), there.sender_name.as_str()), (MediaKind::Image, Some(VIEW), "Ana"));
        assert!(backend.fetch_media("ana", OLD).await.unwrap().ends_with("photo.jpg"));
        // The one of that page that goes before all the others.
        let oldest = lock(&hub.store).messages(ACCOUNT, "ana", None, 500).unwrap().0.remove(0);
        assert_eq!(oldest.id, "demo-older-2-19");

        // They end, also for a program that starts again.
        assert!(backend.load_older("ana", 50).await.unwrap());
        assert!(!backend.load_older("ana", 50).await.unwrap());
        let again = restore(hub.clone(), Arc::downgrade(&hub), ACCOUNT).await.unwrap();
        assert!(!again.load_older("ana", 50).await.unwrap());
        assert!(again.load_older("luis", 50).await.unwrap() && !again.load_older("luis", 50).await.unwrap());
        assert!(hub.get_message(ACCOUNT, "ana", LOST).is_none());
    }

    /// Links a demo account and waits for its conversations.
    pub(crate) async fn link(hub: &Arc<Hub>) -> String {
        set(hub, serde_json::json!({"accounts":{"whatsapp":"matrix"}})).await.unwrap();
        let mut events = hub.subscribe();
        let account = login(hub).await;
        loop {
            match events.recv().await.unwrap() {
                Event::Account { account: a } if a.id == account && a.state == AccountState::Online => return account,
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn a_second_account_has_conversations_of_its_own() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-second");
        let accounts = [link(&hub).await, link(&hub).await];
        assert_eq!(accounts, ["demo-1", "demo-2"]);
        let Reply::Accounts { accounts: known } = hub.handle(Request::ListAccounts).await else { panic!() };
        assert_eq!(known.iter().map(|a| a.label.as_str()).collect::<Vec<_>>(), ["demo@localhost", "second@localhost"]);
        for account in &known {
            let bridges: Vec<_> = account.bridges.iter().map(|b| (b.network.as_str(), b.connected, b.detail.is_some())).collect();
            assert_eq!(bridges, [("whatsapp", true, false), ("telegram", true, false), ("signal", false, true)]);
            let able = &account.features;
            assert!(able.reply_media && able.edit && able.delete && able.played && able.recording, "{able:?}");
        }
        let chats = |account: &str| lock(&hub.store).chats(Some(account)).unwrap();
        let ids = |account: &str| chats(account).into_iter().map(|c| c.id).collect::<Vec<_>>();
        let (first, second) = (ids("demo-1"), ids("demo-2"));
        assert_eq!(second, ["office", "julia", "wa-climbing", "tg-recipes", "sg-tomas"]);
        assert!(!second.iter().any(|id| first.contains(id)));
        let mut networks: Vec<_> = chats("demo-2").into_iter().filter_map(|c| c.network).collect();
        networks.sort();
        assert_eq!(networks, ["signal", "telegram", "whatsapp"]);
    }

    /// Sends a text through the hub and returns the message shown for it.
    async fn say(hub: &Arc<Hub>, chat: &str, body: &str) -> Message {
        let request = Request::SendText { account: ACCOUNT.into(), chat: chat.into(), body: body.into(), reply_to: Some("q".into()) };
        let Reply::Sent { message } = hub.handle(request).await else { panic!() };
        message
    }

    #[tokio::test]
    async fn the_demo_can_tell_of_a_message_before_and_after_its_time() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-echo");
        link(&hub).await;
        let own = |body: &str| {
            let page = lock(&hub.store).messages(ACCOUNT, "luis", None, 500).unwrap().0;
            page.into_iter().filter(|m| m.outgoing && m.content.preview() == body).collect::<Vec<_>>()
        };
        for body in ["/echo-first", "hello", "/fail-delivered"] {
            let mut events = hub.subscribe();
            let sent = say(&hub, "luis", body).await;
            if body == "/fail-delivered" {
                until("the failure", || own(body)[0].status == Delivery::Failed).await;
                assert_eq!(own(body)[0].id, sent.id);
            }
            until("the message to be sent", || own(body)[0].status == Delivery::Sent).await;
            // Whatever the order, there is one of it at every moment.
            let mut shown = vec![sent.id.clone()];
            let look = |e| match e {
                Event::Messages { messages, .. } => messages.into_iter().find(|m| m.outgoing).map(|m| (m.id, m.replaces, false)),
                Event::MessageRemoved { message, .. } => Some((message, None, true)),
                _ => None,
            };
            tokio::time::sleep(ms(1000)).await;
            for (id, replaces, gone) in told(&mut events, look) {
                if let Some(old) = replaces {
                    shown.retain(|there| *there != old);
                }
                match gone {
                    true => shown.retain(|there| *there != id),
                    false if !shown.contains(&id) => shown.push(id),
                    false => {}
                }
                assert_eq!(shown.len(), 1, "{shown:?}");
            }
            let left = own(body);
            assert_eq!((left.len(), &left[0].id, left[0].reply_to.as_deref()), (1, &shown[0], Some("q")));
            assert!(left[0].id != sent.id && left[0].error.is_none() && left[0].send.is_none());
        }
        // A file fails too when its caption says so.
        let media = OutgoingMedia { caption: Some("/fail".into()), ..Default::default() };
        let result = restore(hub.clone(), Arc::downgrade(&hub), ACCOUNT).await.unwrap().send_media("luis", media).await;
        let failed = result.unwrap_err().downcast::<SendFailed>().unwrap();
        assert_eq!((failed.code, failed.detail.as_deref()), (fail::UNCONFIRMED, Some(ASKED_TO_FAIL)));
    }

    /// The states an account went through, once it has come to that one.
    async fn states_until(events: &mut broadcast::Receiver<Event>, last: AccountState) -> Vec<AccountState> {
        let mut states: Vec<AccountState> = Vec::new();
        while states.last() != Some(&last) {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("a state").unwrap();
            if let Event::Account { account } = event {
                states.push(account.state);
                states.dedup();
            }
        }
        states
    }

    #[tokio::test]
    async fn the_demo_can_be_put_in_any_state() {
        use AccountState::*;
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-states");
        link(&hub).await;
        let mut events = hub.subscribe();
        let error = |message: &str| Error { message: message.into() };
        for (command, state) in [
            ("/error The server is asleep", error("The server is asleep")),
            ("/online", Online),
            ("/error", error(ASKED_TO_FAIL)),
            ("/logout", NeedsLogin),
        ] {
            say(&hub, "luis", command).await;
            assert_eq!(states_until(&mut events, state.clone()).await, [state], "{command}");
        }
        let anew = async || {
            let reply = hub.handle(Request::ReconnectAccount { account: ACCOUNT.into() }).await;
            assert!(matches!(reply, Reply::Ok), "{reply:?}");
        };
        // One that has to be linked again stays so.
        anew().await;
        assert_eq!(states_until(&mut events, NeedsLogin).await, [Connecting, NeedsLogin]);
        say(&hub, "luis", "/online").await;
        assert_eq!(states_until(&mut events, Online).await, [Online]);
        let start = std::time::Instant::now();
        anew().await;
        assert_eq!(states_until(&mut events, Online).await, [Connecting, Online]);
        assert!(start.elapsed() >= ms(1000));
        // An error is over with the connection it came from.
        say(&hub, "luis", "/error x").await;
        states_until(&mut events, error("x")).await;
        anew().await;
        assert_eq!(states_until(&mut events, Online).await, [Connecting, Online]);
    }

    #[tokio::test]
    async fn the_demo_mutes_a_chat_like_a_network() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-mute");
        link(&hub).await;
        let Reply::Accounts { accounts } = hub.handle(Request::ListAccounts).await else { panic!() };
        assert!(accounts[0].features.mute);
        let of = |chat: &str| hub.get_chat(ACCOUNT, chat).map(|c| (c.muted, c.muted_until, c.muted_here)).unwrap();
        let mute = async |chat: &str, until| {
            let request = Request::SetChatMuted { account: ACCOUNT.into(), chat: chat.into(), until, everyone: false };
            assert!(matches!(hub.handle(request).await, Reply::Ok));
        };
        mute("ana", Some(0)).await;
        assert_eq!(of("ana"), (true, None, false));
        mute("ana", None).await;
        assert_eq!(of("ana"), (false, None, false));
        // It takes it away when its time has passed, and only that one.
        let soon = now_ms() + 100;
        mute("ana", Some(soon)).await;
        mute("luis", Some(soon)).await;
        assert_eq!((of("ana"), of("luis")), ((true, Some(soon), false), (true, Some(soon), false)));
        mute("luis", Some(0)).await;
        until("the mute to end", || !of("ana").0).await;
        assert!(now_ms() >= soon && of("ana").1.is_none());
        assert_eq!(of("luis"), (true, None, false));
        // Also one whose end came while it was not connected.
        mute("ana", Some(now_ms() + 60_000)).await;
        let ended = Chat { muted_until: Some(now_ms() - 1), ..hub.get_chat(ACCOUNT, "ana").unwrap() };
        hub.upsert_chat(ended);
        assert!(of("ana").0);
        assert!(matches!(hub.handle(Request::ReconnectAccount { account: ACCOUNT.into() }).await, Reply::Ok));
        until("the old mute to end", || !of("ana").0).await;
    }

    #[tokio::test]
    async fn the_stickers_of_the_demo_come_only_when_they_are_wanted() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-stickers");
        link(&hub).await;
        let all = || lock(&hub.store).stickers().unwrap().len();
        let drawn = || files(&hub).iter().filter(|name| name.starts_with("sticker-own-")).count();
        set(&hub, serde_json::json!({"stickers": {"import": false}})).await.unwrap();
        say(&hub, "ana", "/stickers").await;
        let mut events = hub.subscribe();
        assert!(matches!(hub.handle(Request::ReconnectAccount { account: ACCOUNT.into() }).await, Reply::Ok));
        states_until(&mut events, AccountState::Online).await;
        tokio::time::sleep(ms(1000)).await;
        // Nothing of them was even read.
        assert_eq!((all(), drawn()), (0, 0));
        // One the user saves comes all the same.
        let sticker = Media { kind: MediaKind::Sticker, ..Default::default() };
        let theirs = Message { account: ACCOUNT.into(), chat: "ana".into(), id: "s".into(), ..Default::default() };
        hub.upsert_message(Message { content: Content::Media(sticker), ..theirs }, false);
        let save = Request::SaveSticker { account: ACCOUNT.into(), chat: "ana".into(), message: "s".into(), network: None };
        let reply = hub.handle(save).await;
        assert!(!matches!(reply, Reply::Error { .. }), "{reply:?}");
        assert_eq!((all(), drawn()), (1, 0));
        set(&hub, serde_json::json!({"stickers": {"import": true}})).await.unwrap();
        until("the stickers of the account", || all() == 1 + STICKERS.len()).await;
        // Off again, those that are here stay.
        set(&hub, serde_json::json!({"stickers": {"import": false}})).await.unwrap();
        assert_eq!(all(), 1 + STICKERS.len());
    }

    #[tokio::test]
    async fn the_demo_edits_and_deletes() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-edit");
        link(&hub).await;
        let ask = async |request| assert!(matches!(hub.handle(request).await, Reply::Ok));
        let id = "demo-quote-text";
        let (account, chat, message) = (ACCOUNT.to_string(), "ana".to_string(), id.to_string());
        let body = "I would go back there now".to_string();
        let edit = Request::EditMessage { account: account.clone(), chat: chat.clone(), message: message.clone(), body, entities: None };
        ask(edit).await;
        let there = || hub.get_message(ACCOUNT, "ana", id).unwrap();
        assert!(there().edited && there().content.preview() == "I would go back there now" && there().reply.is_some());
        ask(Request::DeleteMessage { account, chat, message, for_everyone: true }).await;
        assert!(there().content == Content::Deleted && there().reply.is_none());
    }

    #[tokio::test]
    async fn a_text_can_ask_for_a_call() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("demo-calls");
        link(&hub).await;
        let mut events = hub.subscribe();
        let mut next = async || loop {
            if let Event::Call { call } = events.recv().await.unwrap() {
                return call;
            }
        };
        say(&hub, "ana", "/videocall").await;
        let call = next().await;
        assert_eq!((call.state, call.video, call.outgoing, call.peer_name.as_str()), (CallState::Ringing, true, false, "Ana"));
        let ask = async |action| hub.handle(Request::Call { account: ACCOUNT.into(), action }).await;
        assert!(matches!(ask(CallAction::Reject { call: call.id }).await, Reply::Ok));
        assert_eq!(next().await.ended.as_deref(), Some("declined"));
        say(&hub, "family", "/call busy").await;
        assert_eq!(next().await.peer_name, "Family");
        assert_eq!(next().await.ended.as_deref(), Some("busy"));
        // It did what it was told: it does not say it again.
        assert!(!hub.get_chat(ACCOUNT, "family").unwrap().preview.contains("You said"));

        // A call does not outlive its account.
        let Reply::Call { .. } = ask(CallAction::Start { chat: "ana".into(), video: true }).await else { panic!() };
        next().await;
        assert!(matches!(hub.handle(Request::RemoveAccount { account: ACCOUNT.into() }).await, Reply::Ok));
        assert!(next().await.ended.is_some());
        let Reply::Calls { calls } = hub.handle(Request::ListCalls).await else { panic!() };
        assert!(calls.is_empty());
    }
}
