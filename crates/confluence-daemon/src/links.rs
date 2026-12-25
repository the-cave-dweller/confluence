//! What a link looks like: the title, the text and the picture its page gives
//! of itself. Nothing is fetched because a message arrived: only when an
//! interface asks, and only while the user wants it, since the site learns that
//! somebody here has the link.
//!
//! An address is somebody else's word. So nothing is asked of this device or of
//! the network it is in, whatever an address or its answers lead to; what comes
//! is limited in time and in size; and a picture is drawn anew before anybody
//! is shown it.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::io::{Cursor, ErrorKind, Read};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use confluence_core::backend::Host;
use confluence_core::model::*;
use confluence_core::paths;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::{Agent, ResponseExt};
use url::Url;

use crate::hub::{Hub, lock, now_ms};
use crate::samples;

/// How long what was fetched is kept.
pub const KEPT: Duration = Duration::from_secs(7 * 86_400);
/// The same for a site that could not be reached.
const UNREACHED: Duration = Duration::from_secs(600);
const CONNECT: Duration = Duration::from_secs(5);
/// For the page and its picture together, with every address they lead to.
const IN_ALL: Duration = Duration::from_secs(10);
const REDIRECTS: u32 = 3;
const PAGE: usize = 512_000;
const PICTURE: usize = 2_000_000;
/// The longest side of a picture as it is kept, and of one that is read.
const SIDE: u32 = 800;
const WIDEST: u32 = 8192;
/// Pages that are fetched at the same time.
const AT_ONCE: usize = 4;
/// The longest address that is looked at.
const ADDRESS: usize = 2048;
/// Characters of what is shown.
const TITLE: usize = 200;
const DESCRIPTION: usize = 400;
const SITE: usize = 80;
/// What a site is told of who asks. Many give nothing to what is no browser.
const AGENT: &str = "Mozilla/5.0 (compatible; confluenced)";

/// Where a link of the demo leads, which is never asked.
pub const EXAMPLE: &str = "https://example.org/";

/// Where the previews are kept.
pub fn dir() -> PathBuf {
    paths::cache_dir().join("links")
}

/// Fetches the previews, and has each fetched once.
#[derive(Default)]
pub struct Links {
    fetcher: Fetcher,
    /// Whoever comes second for an address waits for the first.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    slots: Slots,
}

struct Slots(Semaphore);

impl Default for Slots {
    fn default() -> Self {
        Slots(Semaphore::new(AT_ONCE))
    }
}

impl Hub {
    /// What a link looks like. Nothing while the user does not want to know,
    /// and for what is no page or says nothing of itself.
    pub(crate) async fn link_preview(&self, url: &str) -> Option<LinkPreview> {
        if !self.wants_previews() {
            return None;
        }
        let address = address(url)?;
        let turn = lock(&self.links.turns).entry(address.to_string()).or_default().clone();
        let found = {
            let _turn = turn.lock().await;
            self.fetched(&address).await
        };
        drop(turn);
        lock(&self.links.turns).retain(|_, turn| Arc::strong_count(turn) > 1);
        // It can take a while, in which the user may have changed their mind.
        found.filter(|_| self.wants_previews()).map(|preview| LinkPreview { url: url.to_string(), ..preview })
    }

    fn wants_previews(&self) -> bool {
        self.settings().privacy.link_previews
    }

    /// The preview of an address, from here if it can be.
    async fn fetched(&self, address: &Url) -> Option<LinkPreview> {
        let is_example = address.as_str() == EXAMPLE && self.has_demo();
        let _slot = match is_example {
            true => None,
            false => {
                let noted = address.clone();
                if let Ok(Some(note)) = self.blocking(move |_| Ok(read(&dir(), &noted))).await {
                    return note.preview;
                }
                self.links.slots.0.acquire().await.ok()
            }
        };
        let (fetcher, address) = (self.links.fetcher.clone(), address.clone());
        let made = move |hub: &Hub| {
            if is_example {
                return example(&dir()).map(Some);
            }
            // Whether it is wanted all the time. It can have waited for long.
            let off = Cell::new(false);
            let wanted = || {
                off.set(off.get() || !hub.wants_previews());
                !off.get()
            };
            let preview = fetcher.look(&address, &dir(), Instant::now() + IN_ALL, &wanted);
            if let Err(trouble) = &preview {
                // Which one it was is nobody's business, not even the log's.
                log::info!("[links] a page could not be had: {trouble}");
            }
            if !wanted() {
                // Its site was not asked, or not for all of it.
                return Ok(None);
            }
            let note = Note { url: address.to_string(), at: now_ms(), reached: preview.is_ok(), preview: preview.ok().flatten() };
            write(&dir(), &note).unwrap_or_else(|e| log::warn!("[links] keeping a preview: {e:#}"));
            Ok(note.preview)
        };
        self.blocking(made).await.unwrap_or_else(|e| {
            log::warn!("[links] {e:#}");
            None
        })
    }
}

/// The address behind a link, without what is not for the site: a name and a
/// password, and the place in the page. Nothing for what is not a page.
fn address(url: &str) -> Option<Url> {
    let mut url = Url::parse(url.trim()).ok().filter(|_| url.len() <= ADDRESS)?;
    if !is_web(&url) || url.set_username("").is_err() || url.set_password(None).is_err() {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|host| !host.is_empty())
}

// ---- What is kept --------------------------------------------------------

/// A preview as it is kept.
#[derive(Serialize, Deserialize, Debug)]
struct Note {
    url: String,
    at: Timestamp,
    /// Its site answered, if only that there is nothing.
    reached: bool,
    preview: Option<LinkPreview>,
}

fn note_of(dir: &Path, address: &str) -> PathBuf {
    let name: String = Sha256::digest(address.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    dir.join(name).with_extension("json")
}

/// What is known of an address, unless that is too old or half of it is gone.
fn read(dir: &Path, address: &Url) -> Option<Note> {
    let note = std::fs::read(note_of(dir, address.as_str())).ok()?;
    let note: Note = serde_json::from_slice(&note).ok().filter(|note: &Note| note.url == address.as_str())?;
    let age = Duration::from_millis(u64::try_from(now_ms() - note.at).ok()?);
    let picture = note.preview.as_ref().and_then(|preview| preview.image.as_ref());
    let is_whole = picture.is_none_or(|path| Path::new(path).is_file());
    (is_whole && age < if note.reached { KEPT } else { UNREACHED }).then_some(note)
}

fn write(dir: &Path, note: &Note) -> Result<()> {
    put(dir, &note_of(dir, &note.url), &serde_json::to_vec(note)?)
}

/// Writes a file that only the user can read, all of it or nothing.
fn put(dir: &Path, file: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    crate::private_dir(dir);
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    std::fs::write(&part, bytes)?;
    let _ = std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o600));
    std::fs::rename(&part, file)?;
    Ok(())
}

/// The card of the demo's link.
fn example(dir: &Path) -> Result<LinkPreview> {
    let image = dir.join("example.jpg");
    if !image.is_file() {
        put(dir, &image, &samples::card())?;
    }
    Ok(LinkPreview {
        url: EXAMPLE.into(),
        site: Some("Example".into()),
        title: Some("A weekend at the lake".into()),
        description: Some("Paths, boats and the last train back: all that two days need.".into()),
        image: Some(image.to_string_lossy().into_owned()),
    })
}

// ---- What is fetched -----------------------------------------------------

/// Why something could not be had, in words of ours: those of the libraries
/// can name the site, and the address with whatever it holds.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Trouble(&'static str);

const LATE: Trouble = Trouble("it takes too long");
const INSIDE: Trouble = Trouble("it does not lead outside");
const PROXY: Trouble = Trouble("there is a proxy, which could lead anywhere");
const BUSY: Trouble = Trouble("its site has trouble of its own");
const TOO_LARGE: Trouble = Trouble("it is too large");
const NO_PICTURE: Trouble = Trouble("it is not a picture");
const NOT_KEPT: Trouble = Trouble("it could not be kept");

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl From<ureq::Error> for Trouble {
    fn from(e: ureq::Error) -> Self {
        match e {
            ureq::Error::Timeout(_) => LATE,
            ureq::Error::HostNotFound => Trouble("there is no such site"),
            // It is `Outside` that says so.
            ureq::Error::Io(e) if e.get_ref().is_some_and(|e| e.is::<Trouble>()) => INSIDE,
            ureq::Error::Io(e) if e.kind() == ErrorKind::TimedOut => LATE,
            ureq::Error::Io(_) | ureq::Error::ConnectionFailed => Trouble("the connection failed"),
            ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Pem(_) => Trouble("its site cannot be trusted"),
            _ => Trouble("its site answers nothing that can be read"),
        }
    }
}

impl std::error::Error for Trouble {}

/// Asks the sites.
#[derive(Clone, Default, Debug)]
struct Fetcher {
    /// The one address of this device that a test may ask.
    #[cfg(test)]
    own: Arc<std::sync::OnceLock<std::net::SocketAddr>>,
}

/// What a site answered.
struct Answer {
    /// Where it was in the end.
    url: Url,
    mime: String,
    charset: Option<String>,
    body: Vec<u8>,
}

impl Fetcher {
    /// What a page says of itself. An error: it could not be asked. Nothing is
    /// asked any more once it is not `wanted`. Blocks.
    fn look(&self, address: &Url, dir: &Path, until: Instant, wanted: &dyn Fn() -> bool) -> Result<Option<LinkPreview>, Trouble> {
        if !wanted() {
            return Ok(None);
        }
        // It would find the addresses in our place, and could be on this device.
        if ureq::Proxy::try_from_env().is_some() {
            return Err(PROXY);
        }
        // What is said of a page is at its beginning.
        let has_head = |page: &[u8]| find(page, b"</head").is_some();
        let page = self.get(address, "text/html,application/xhtml+xml", until, PAGE, has_head)?;
        let Some(page) = page.filter(|page| matches!(page.mime.as_str(), "text/html" | "application/xhtml+xml")) else {
            return Ok(None);
        };
        let about = about(&text_of(&page.body, page.charset.as_deref()));
        let picture = about.image.and_then(|image| page.url.join(&image).ok()).filter(|url| is_web(url) && wanted());
        // One without a picture is one still.
        let image = picture.and_then(|picture| {
            self.picture(&picture, until, &note_of(dir, address.as_str())).unwrap_or_else(|trouble| {
                log::info!("[links] a picture could not be had: {trouble}");
                None
            })
        });
        if about.title.is_none() && about.description.is_none() && image.is_none() {
            return Ok(None);
        }
        let host = || page.url.host_str().map(|host| host.trim_start_matches("www.").to_string());
        Ok(Some(LinkPreview {
            url: address.to_string(),
            site: about.site.or_else(host),
            title: about.title,
            description: about.description,
            image: image.map(|path| path.to_string_lossy().into_owned()),
        }))
    }

    /// Fetches a picture and keeps it next to its note, no larger than it is
    /// shown.
    fn picture(&self, address: &Url, until: Instant, note: &Path) -> Result<Option<PathBuf>, Trouble> {
        let limit = PICTURE + 1;
        let Some(answer) = self.get(address, "image/*", until, limit, |_| false)? else { return Ok(None) };
        if answer.body.len() == limit {
            return Err(TOO_LARGE);
        }
        let mut reader = image::ImageReader::new(Cursor::new(answer.body)).with_guessed_format().map_err(|_| NO_PICTURE)?;
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(WIDEST), Some(WIDEST));
        limits.max_alloc = Some(128 << 20);
        reader.limits(limits);
        let picture = reader.decode().map_err(|_| NO_PICTURE)?;
        let picture = if picture.width().max(picture.height()) > SIDE { picture.thumbnail(SIDE, SIDE) } else { picture };
        let mut drawn = Cursor::new(Vec::new());
        let (made, ending) = if picture.color().has_alpha() && picture.to_rgba8().pixels().any(|pixel| pixel.0[3] < 255) {
            (picture.to_rgba8().write_to(&mut drawn, image::ImageFormat::Png), "png")
        } else {
            (picture.to_rgb8().write_to(&mut drawn, image::ImageFormat::Jpeg), "jpg")
        };
        made.map_err(|_| NO_PICTURE)?;
        let file = note.with_extension(ending);
        put(note.parent().ok_or(NOT_KEPT)?, &file, &drawn.into_inner()).map_err(|_| NOT_KEPT)?;
        Ok(Some(file))
    }

    /// Asks for an address and reads the answer up to `limit`, or until there
    /// is `enough` of it. Nothing: its site has nothing there. An error: that
    /// is not known.
    fn get(
        &self,
        address: &Url,
        accept: &str,
        until: Instant,
        limit: usize,
        enough: impl Fn(&[u8]) -> bool,
    ) -> Result<Option<Answer>, Trouble> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(LATE);
        }
        let config = Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .max_redirects(REDIRECTS)
            .max_idle_connections(0)
            .user_agent(AGENT)
            .accept(accept)
            .timeout_global(Some(left))
            .timeout_resolve(Some(CONNECT))
            .timeout_connect(Some(CONNECT))
            .build();
        let outside = Outside {
            find: DefaultResolver::default(),
            #[cfg(test)]
            of: self.clone(),
        };
        let agent = Agent::with_parts(config, DefaultConnector::default(), outside);
        let mut answer = match agent.get(address.as_str()).call() {
            Ok(answer) => answer,
            Err(ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        match answer.status().as_u16() {
            200..=299 => {}
            // It may be another answer a little later.
            408 | 429 | 500.. => return Err(BUSY),
            _ => return Ok(None),
        }
        let Ok(url) = Url::parse(&answer.get_uri().to_string()) else { return Ok(None) };
        let body = answer.body_mut();
        let mime = body.mime_type().unwrap_or_default().to_ascii_lowercase();
        let charset = body.charset().map(str::to_ascii_lowercase);
        let mut reader = body.as_reader().take(limit as u64);
        let (mut body, mut some) = (Vec::new(), [0; 16 << 10]);
        loop {
            let read = reader.read(&mut some).map_err(ureq::Error::from)?;
            // What was cut in two belongs together.
            let from = body.len().saturating_sub(16);
            body.extend_from_slice(&some[..read]);
            if read == 0 || enough(&body[from..]) {
                break;
            }
        }
        Ok(Some(Answer { url, mime, charset, body }))
    }
}

/// Finds where a name leads, and refuses what does not lead outside. Every
/// connection goes to what it found: a name cannot lead elsewhere afterwards,
/// and what an answer points to is looked at too.
struct Outside {
    find: DefaultResolver,
    #[cfg(test)]
    of: Fetcher,
}

impl fmt::Debug for Outside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Outside")
    }
}

impl Resolver for Outside {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.find.resolve(uri, config, timeout)?;
        #[cfg(test)]
        if found.iter().all(|address| Some(address) == self.of.own.get()) {
            return Ok(found);
        }
        if found.iter().all(|address| is_outside(address.ip())) {
            return Ok(found);
        }
        Err(std::io::Error::other(INSIDE).into())
    }
}

/// Whether an address is one of the internet: not this device, nor the network
/// it is in, nor any that means something else to everybody.
fn is_outside(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [a, b, c, _] = address.octets();
            let is_shared = a == 100 && (64..128).contains(&b);
            let is_for_tests = a == 198 && (18..20).contains(&b);
            !(a == 0
                || a >= 224
                || address.is_loopback()
                || address.is_private()
                || address.is_link_local()
                || address.is_documentation()
                || (a, b, c) == (192, 0, 0)
                || is_shared
                || is_for_tests)
        }
        IpAddr::V6(address) => {
            let part = address.segments();
            // An address of the older kind, inside of one of these.
            let within = |high: u16, low: u16| {
                let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
                is_outside(IpAddr::V4(Ipv4Addr::new(a, b, c, d)))
            };
            match part {
                [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => within(high, low),
                [0x2002, high, low, ..] => within(high, low),
                [0x2001, 0 | 0xdb8, ..] => false,
                // The only ones that were given out.
                _ => part[0] & 0xe000 == 0x2000,
            }
        }
    }
}

// ---- What a page says ----------------------------------------------------

/// What was found in a page.
#[derive(Default, PartialEq, Debug)]
struct About {
    title: Option<String>,
    description: Option<String>,
    site: Option<String>,
    image: Option<String>,
}

/// Where some letters are, small or capital. `wanted` has small ones.
fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    text.windows(wanted.len()).position(|part| part.eq_ignore_ascii_case(wanted))
}

/// Reads what a page says of itself for others to show, or the title it has.
fn about(page: &str) -> About {
    let (mut about, mut title) = (About::default(), None);
    let mut rest = page;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end..]);
            continue;
        }
        let name = &rest[..rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len())];
        rest = &rest[name.len()..];
        let name = name.to_ascii_lowercase();
        let inside = |rest: &str| find(rest.as_bytes(), format!("</{name}").as_bytes()).unwrap_or(rest.len());
        match name.as_str() {
            "meta" => {
                let (words, after) = attributes(rest);
                rest = after;
                let word = |name: &str| words.iter().find(|(word, _)| word == name).map(|(_, value)| value.as_str());
                let property = word("property").or_else(|| word("name")).unwrap_or_default().trim().to_ascii_lowercase();
                let place = match property.as_str() {
                    "og:title" => &mut about.title,
                    "og:description" => &mut about.description,
                    "og:site_name" => &mut about.site,
                    "og:image" | "og:image:url" | "og:image:secure_url" => &mut about.image,
                    _ => continue,
                };
                let value = word("content").map(plain).filter(|value| !value.is_empty());
                *place = place.take().or(value);
            }
            "title" if title.is_none() => {
                let (_, after) = attributes(rest);
                let end = inside(after);
                title = Some(plain(&after[..end])).filter(|title| !title.is_empty());
                rest = &after[end..];
            }
            // What is in these is no page, or has a title of its own.
            "script" | "style" | "svg" | "template" | "textarea" => rest = &rest[inside(rest)..],
            _ => {}
        }
    }
    About {
        title: about.title.or(title).map(|text| cut(text, TITLE)),
        description: about.description.map(|text| cut(text, DESCRIPTION)),
        site: about.site.map(|text| cut(text, SITE)),
        image: about.image,
    }
}

/// The attributes of a tag, whose name was read, and what follows it.
fn attributes(tag: &str) -> (Vec<(String, String)>, &str) {
    let (mut found, mut rest) = (Vec::new(), tag);
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() || rest.starts_with('>') {
            return (found, rest.strip_prefix('>').unwrap_or(rest));
        }
        let ends = |c: char| c.is_ascii_whitespace() || matches!(c, '=' | '>' | '/');
        // One that starts with that character is a name all the same.
        let first = rest.chars().next().map_or(0, char::len_utf8);
        let end = rest[first..].find(ends).map_or(rest.len(), |end| first + end);
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let inside = &after[quote.map_or(0, char::len_utf8)..];
            let end = match quote {
                Some(quote) => inside.find(quote),
                None => inside.find(|c: char| c.is_ascii_whitespace() || c == '>'),
            };
            value = &inside[..end.unwrap_or(inside.len())];
            rest = &inside[value.len()..];
            rest = quote.and_then(|quote| rest.strip_prefix(quote)).unwrap_or(rest);
        }
        found.push((name, value.to_string()));
    }
}

/// A text as it is shown: with the characters it names, on one line, and
/// without those that change how what is next to it is read.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let named = rest.char_indices().take(12).find(|(_, c)| *c == ';').and_then(|(end, _)| Some((character(&rest[..end])?, end)));
        match named {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    let turns = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    out.retain(|c| !turns(c) && (!c.is_control() || c.is_whitespace()));
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The characters from U+00A0 on by their names in a page.
const LATIN: &str = "nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy reg macr deg plusmn sup2 sup3 acute \
                     micro para middot cedil sup1 ordm raquo frac14 frac12 frac34 iquest Agrave Aacute Acirc Atilde Auml Aring \
                     AElig Ccedil Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc Otilde Ouml \
                     times Oslash Ugrave Uacute Ucirc Uuml Yacute THORN szlig agrave aacute acirc atilde auml aring aelig ccedil \
                     egrave eacute ecirc euml igrave iacute icirc iuml eth ntilde ograve oacute ocirc otilde ouml divide oslash \
                     ugrave uacute ucirc uuml yacute thorn yuml";

fn character(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let hex = number.strip_prefix(['x', 'X']);
        let number = hex.map_or_else(|| number.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok())?;
        return char::from_u32(number).filter(|c| *c != '\0');
    }
    let known = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "hellip" => '…',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bull" => '•',
        "euro" => '€',
        "trade" => '™',
        _ => {
            let at = LATIN.split_whitespace().position(|known| known == name)?;
            return char::from_u32(0xa0 + at as u32);
        }
    };
    Some(known)
}

fn cut(text: String, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        None => text,
        Some(_) => text.chars().take(limit - 1).collect::<String>().trim_end().to_string() + "…",
    }
}

/// What Windows has where the others have nothing, from 0x80 on.
const WINDOWS: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}Ž\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}žŸ";

/// The text of a page. Every one that says nothing else is read as UTF-8, and
/// so is one in a set of characters that is not known here.
fn text_of(page: &[u8], charset: Option<&str>) -> String {
    let said = || {
        let start = &page[..page.len().min(2048)];
        let at = find(start, b"charset=")? + 8;
        let name = start[at..].iter().skip_while(|b| matches!(b, b'"' | b'\'' | b' '));
        let name: Vec<u8> = name.take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')).copied().collect();
        String::from_utf8(name).ok().map(|name| name.to_ascii_lowercase())
    };
    let charset = charset.map(|name| name.trim_matches('"').to_string()).or_else(said);
    match charset.as_deref() {
        Some("iso-8859-1" | "latin1" | "windows-1252" | "us-ascii" | "ascii" | "cp1252" | "iso-8859-15") => {
            let windows: Vec<char> = WINDOWS.chars().collect();
            page.iter().map(|b| windows.get(usize::from(*b).wrapping_sub(0x80)).copied().unwrap_or(char::from(*b))).collect()
        }
        _ => String::from_utf8_lossy(page).into_owned(),
    }
}

#[cfg(test)]
#[path = "links/tests.rs"]
mod tests;
