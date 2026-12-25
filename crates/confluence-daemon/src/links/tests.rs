// See the tests of the hub about the lock.
#![allow(clippy::await_holding_lock)]

use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};

use confluence_core::ipc::{Reply, Request};

use super::*;
use crate::hub::tests::{Fake, hub_on, link, set};
use crate::stickers::tests::{ENV, Folder, folder, png, scratch};
use crate::store::Store;

/// What a site of the test answers: the lines at the beginning, and the rest.
type Answers = HashMap<&'static str, (String, Vec<u8>)>;

/// A site on this device, which notes what it is asked. It ends with the test.
struct Site {
    address: SocketAddr,
    asked: Arc<Mutex<Vec<String>>>,
    serving: Option<std::thread::JoinHandle<()>>,
}

impl Site {
    fn new(answers: impl FnOnce(SocketAddr) -> Answers) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (answers, asked) = (answers(address), Arc::<Mutex<Vec<String>>>::default());
        let noted = asked.clone();
        let serving = std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let Some(request) = heard(&mut stream) else { return };
                let path = request.split(' ').nth(1).unwrap().to_string();
                lock(&noted).push(request);
                if path == "/slow" {
                    // It says nothing for longer than anybody waits.
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.read(&mut [0]);
                    continue;
                }
                let nothing = || ("404 Not Found\r\nContent-Type: text/html".to_string(), b"<title>Lost</title>".to_vec());
                let (head, body) = answers.get(path.as_str()).cloned().unwrap_or_else(nothing);
                let length = body.len();
                let _ = write!(stream, "HTTP/1.1 {head}\r\nSet-Cookie: who=me\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&body);
            }
        });
        Site { address, asked, serving: Some(serving) }
    }

    fn url(&self, path: &str) -> Url {
        Url::parse(&format!("http://{}{path}", self.address)).unwrap()
    }

    fn paths(&self) -> Vec<String> {
        lock(&self.asked).iter().map(|request| request.split(' ').nth(1).unwrap().to_string()).collect()
    }

    /// One that may ask this site, and nobody else here.
    fn fetcher(&self) -> Fetcher {
        let fetcher = Fetcher::default();
        fetcher.own.set(self.address).unwrap();
        fetcher
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        // One that asks for nothing ends it.
        drop(TcpStream::connect(self.address));
        let ended = self.serving.take().map(std::thread::JoinHandle::join);
        assert!(ended.is_none_or(|ended| ended.is_ok()) || std::thread::panicking());
    }
}

fn heard(stream: &mut TcpStream) -> Option<String> {
    let (mut request, mut some) = (Vec::new(), [0; 1024]);
    while !request.ends_with(b"\r\n\r\n") {
        match stream.read(&mut some) {
            Ok(0) | Err(_) => return None,
            Ok(n) => request.extend_from_slice(&some[..n]),
        }
    }
    String::from_utf8(request).ok()
}

fn html(body: &str) -> (String, Vec<u8>) {
    ("200 OK\r\nContent-Type: text/html; charset=utf-8".into(), body.as_bytes().to_vec())
}

fn picture(bytes: Vec<u8>) -> (String, Vec<u8>) {
    ("200 OK\r\nContent-Type: image/png".into(), bytes)
}

fn leads_to(place: &str) -> (String, Vec<u8>) {
    (format!("302 Found\r\nLocation: {place}"), Vec::new())
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

const PAGE_OF_A_PLACE: &str = r#"<html><head><title>Not this one</title>
<meta property="og:title" content="A place &amp; a name">
<meta property='og:description' content='Two lines
   of it'><meta content="Places" property=og:site_name>
<meta property="og:image" content="/big.png"/></head><body>"#;

#[test]
fn a_page_says_what_it_is() {
    let all = about(PAGE_OF_A_PLACE);
    let text = |text: &str| Some(text.to_string());
    let expected = About {
        title: text("A place & a name"),
        description: text("Two lines of it"),
        site: text("Places"),
        image: text("/big.png"),
    };
    assert_eq!(all, expected);
    // Without that it has a title of its own, but not one in a drawing, in a
    // comment or in a program.
    let page = "<!-- <title>no</title> --><script>'<title>no</title>'</script><svg><title>no</title></svg>\
                <TITLE lang=es>\n Caf&eacute; &#x2014; &#241;and&uacute;&nbsp;&bogus; & \u{202e}more </TITLE>";
    assert_eq!(about(page), About { title: text("Café — ñandú &bogus; & more"), ..About::default() });
    // The first that says something.
    let page = "<meta property=og:title content=' '><meta name=og:title content=one><meta property=og:title content=two>";
    assert_eq!(about(page).title, text("one"));
    assert_eq!(about(&format!("<title>{}</title>", "é ".repeat(500))).title.unwrap().chars().count(), TITLE);
    // Nothing breaks what ends in the middle, or was never a page.
    for page in ["", "<", "<!--", "<meta", "<meta a", "<meta a=", "<meta a='", "<meta a=\"é", "<title", "<title>", "<é>", "<meta = = é=>", "&", "a&#;b"] {
        assert_eq!(about(page), About::default(), "{page}");
    }
}

#[test]
fn letters_are_read_as_the_page_writes_them() {
    assert_eq!(text_of("ñandú".as_bytes(), None), "ñandú");
    assert_eq!(text_of(b"caf\xe9 \x80", Some("ISO-8859-1".to_lowercase().as_str())), "café €");
    assert_eq!(text_of(b"<meta charset='windows-1252'>\x93a\x94", None), "<meta charset='windows-1252'>“a”");
    // One that is not known here loses only what it cannot say.
    assert_eq!(text_of(b"plain \xff", Some("koi8-r")), "plain \u{fffd}");
}

#[test]
fn only_what_is_outside_is_asked() {
    for address in [
        "0.0.0.0", "10.0.0.1", "100.64.0.1", "127.0.0.1", "127.9.9.9", "169.254.169.254", "172.16.0.1", "192.0.0.1", "192.0.2.1", "192.168.1.1",
        "198.18.0.1", "224.0.0.1", "240.0.0.1", "255.255.255.255", "::", "::1", "::7f00:1", "::ffff:127.0.0.1", "::ffff:192.168.1.1", "64:ff9b::10.0.0.1",
        "64:ff9b:1::1", "2001:db8::1", "2001::1", "2002:7f00:1::", "fc00::1", "fd12::1", "fe80::1", "fec0::1", "ff02::1",
    ] {
        assert!(!is_outside(address.parse().unwrap()), "{address}");
    }
    for address in ["1.1.1.1", "100.128.0.1", "172.32.0.1", "192.0.1.1", "2606:4700::1111", "::ffff:1.1.1.1", "64:ff9b::1.1.1.1", "2002:101:101::"] {
        assert!(is_outside(address.parse().unwrap()), "{address}");
    }
}

#[test]
fn an_address_is_that_of_a_page() {
    let is = |url: &str| address(url).map(|url| url.to_string());
    assert_eq!(is(" https://me:secret@Example.org#there ").as_deref(), Some("https://example.org/"));
    assert_eq!(is("http://example.org:8080/a?b=c#d").as_deref(), Some("http://example.org:8080/a?b=c"));
    for url in ["", "example.org", "ftp://example.org/", "file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "http://", "mailto:a@example.org"] {
        assert_eq!(is(url), None, "{url}");
    }
    assert_eq!(is(&format!("https://example.org/{}", "a".repeat(ADDRESS))), None);
}

#[test]
fn a_page_is_read_with_its_picture() {
    let dir = folder("links-page");
    let site = Site::new(|_| {
        HashMap::from([
            ("/page", html(PAGE_OF_A_PLACE)),
            ("/plain", html("<title>Only a title</title>")),
            ("/empty", html("<p>nothing</p>")),
            ("/big.png", picture(png([1, 2, 3, 128], 1600, 400))),
            ("/file", ("200 OK\r\nContent-Type: application/pdf".into(), b"<title>no</title>".to_vec())),
        ])
    });
    let fetcher = site.fetcher();
    let look = |path: &str| fetcher.look(&site.url(path), &dir, soon(), &|| true).unwrap();
    let found = look("/page").unwrap();
    let image = found.image.clone().unwrap();
    assert_eq!((found.title.as_deref(), found.site.as_deref()), (Some("A place & a name"), Some("Places")));
    // Drawn anew, no larger than it is shown.
    assert!(Path::new(&image).starts_with(&*dir) && image.ends_with(".png"));
    assert_eq!(image::image_dimensions(&image).unwrap(), (800, 200));
    // It is told nothing it does not need, also when it is asked again.
    let asked = lock(&site.asked).clone();
    assert_eq!(site.paths(), ["/page", "/big.png"]);
    for request in &asked {
        let request = request.to_lowercase();
        assert!(!["cookie", "referer", "accept-language", "authorization"].iter().any(|word| request.contains(word)), "{request}");
    }
    let found = look("/plain").unwrap();
    assert_eq!((found.title.as_deref(), found.site.as_deref(), found.image), (Some("Only a title"), Some("127.0.0.1"), None));
    assert_eq!((look("/empty"), look("/file"), look("/lost")), (None, None, None));
}

#[test]
fn what_is_too_much_is_left() {
    let dir = folder("links-much");
    let site = Site::new(|_| {
        let far = |before: usize| html(&format!("<meta property=og:title content=near>{}<title>far</title>", " ".repeat(before)));
        let mut heavy = png([1, 2, 3, 255], 10, 10);
        heavy.resize(PICTURE + 1, 0);
        HashMap::from([
            ("/far", html(&format!("{}<title>far</title>", " ".repeat(PAGE)))),
            ("/near", far(PAGE)),
            ("/heavy", html("<title>a</title><meta property=og:image content=heavy.png>")),
            ("/heavy.png", picture(heavy)),
            ("/wide", html("<title>a</title><meta property=og:image content=wide.png>")),
            ("/wide.png", picture(png([1, 2, 3, 255], WIDEST + 1, 1))),
            ("/odd", html("<title>a</title><meta property=og:image content='data:image/png;base64,AAAA'>")),
            ("/drawing", html("<title>a</title><meta property=og:image content=drawing>")),
            ("/drawing.svg", ("200 OK\r\nContent-Type: image/svg+xml".into(), b"<svg/>".to_vec())),
        ])
    });
    let look = |path: &str, until: Instant| site.fetcher().look(&site.url(path), &dir, until, &|| true);
    assert_eq!(look("/far", soon()).unwrap(), None);
    assert_eq!(look("/near", soon()).unwrap().unwrap().title.as_deref(), Some("near"));
    for path in ["/heavy", "/wide", "/odd", "/drawing"] {
        let found = look(path, soon()).unwrap().unwrap();
        assert_eq!((found.title.as_deref(), found.image), (Some("a"), None), "{path}");
    }
    assert!(dir.read_dir().unwrap().next().is_none());
    let start = Instant::now();
    assert_eq!(look("/slow", start + Duration::from_millis(300)), Err(LATE));
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn nothing_leads_back_inside() {
    let dir = folder("links-inside");
    let inside = Site::new(|_| HashMap::from([("/", html("<title>secret</title>")), ("/a.png", picture(png([1, 2, 3, 255], 10, 10)))]));
    let site = Site::new(|own| {
        let port = own.port();
        HashMap::from([
            ("/1", leads_to("/2")),
            ("/2", leads_to("3")),
            ("/3", leads_to("/end")),
            ("/0", leads_to("/1")),
            ("/end", html("<title>end</title><meta property=og:image content=/none.png>")),
            ("/inside", leads_to(&format!("http://{}/", inside.address))),
            ("/by-name", leads_to(&format!("http://localhost:{}/", inside.address.port()))),
            // The same place, by another of its names.
            ("/number", leads_to(&format!("http://2130706433:{port}/end"))),
            ("/router", leads_to("http://192.168.1.1:9/")),
            ("/file", leads_to("file:///etc/hostname")),
            ("/picture", html(&format!("<title>end</title><meta property=og:image content='http://{}/a.png'>", inside.address))),
        ])
    });
    let fetcher = site.fetcher();
    let look = |url: &Url| fetcher.look(url, &dir, soon(), &|| true);
    assert_eq!(look(&site.url("/1")).unwrap().unwrap().title.as_deref(), Some("end"));
    // One more is one too many.
    assert_eq!(look(&site.url("/0")).unwrap(), None);
    for path in ["/inside", "/by-name", "/router"] {
        assert_eq!(look(&site.url(path)), Err(INSIDE), "{path}");
    }
    assert!(!matches!(look(&site.url("/file")), Ok(Some(_))));
    let found = look(&site.url("/picture")).unwrap().unwrap();
    assert_eq!((found.title.as_deref(), found.image), (Some("end"), None));
    assert!(inside.paths().is_empty());
    // It is the address that counts, not how it is written.
    assert!(look(&site.url("/number")).unwrap().is_some());
    // Nor is one asked that was not named here.
    for url in [inside.url("/"), Url::parse(&format!("http://localhost:{}/", inside.address.port())).unwrap()] {
        assert_eq!(Fetcher::default().look(&url, &dir, soon(), &|| true), Err(INSIDE));
    }
    assert!(inside.paths().is_empty());
}

#[test]
fn what_goes_wrong_names_no_site() {
    let dir = folder("links-trouble");
    let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let site = Site::new(|_| {
        HashMap::from([
            ("/invite", leads_to("http://bad host.example/private/token=abc")),
            ("/half", leads_to("http://[half/private/token=abc")),
            ("/busy", ("503 token=abc\r\nContent-Type: text/html".to_string(), Vec::new())),
            ("/broken", ("200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: token=abc".to_string(), Vec::new())),
        ])
    });
    let fetcher = site.fetcher();
    let nowhere = Fetcher::default();
    nowhere.own.set(gone).unwrap();
    let mut said = Vec::new();
    for (fetcher, url) in [
        (&fetcher, site.url("/invite")),
        (&fetcher, site.url("/half")),
        (&fetcher, site.url("/busy")),
        (&fetcher, site.url("/broken")),
        (&nowhere, Url::parse(&format!("http://{gone}/token=abc")).unwrap()),
        (&nowhere, Url::parse("http://127.0.0.1:1/token=abc").unwrap()),
    ] {
        if let Err(trouble) = fetcher.look(&url, &dir, soon(), &|| true) {
            said.push(trouble.to_string());
        }
    }
    assert!(said.len() >= 4, "{said:?}");
    // What a certificate is said to be good for, and what is no address.
    let name = "host.example/token=abc";
    said.push(Trouble::from(ureq::Error::BadUri(name.into())).to_string());
    said.push(Trouble::from(ureq::Error::Io(std::io::Error::other(name))).to_string());
    for text in said {
        let named = ["token", "abc", "example", "half", "private", "127.", "/", ":"].iter().find(|part| text.contains(**part));
        assert_eq!(named, None, "{text}");
    }
}

/// A hub that may ask that site, and whether the user wants to know.
fn hub_for(name: &str, site: &Site) -> (Arc<Hub>, Folder) {
    let dir = scratch(name);
    let hub = hub_on(Store::in_memory(), &dir, Default::default());
    hub.links.fetcher.own.set(site.address).unwrap();
    (hub, dir)
}

async fn wants(hub: &Arc<Hub>, previews: bool) {
    set(hub, serde_json::json!({"privacy": {"link_previews": previews}})).await.unwrap();
}

async fn preview(hub: &Arc<Hub>, url: &str) -> Option<LinkPreview> {
    match hub.handle(Request::LinkPreview { url: url.into() }).await {
        Reply::LinkPreview { preview } => preview,
        other => panic!("{other:?}"),
    }
}

/// Has what is kept of an address be as old as that.
fn ages(address: &Url, age: Duration) {
    let file = note_of(&dir(), address.as_str());
    let mut note: Note = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    note.at = now_ms() - age.as_millis() as i64;
    write(&dir(), &note).unwrap();
}

#[tokio::test]
async fn nothing_is_asked_while_the_user_does_not_want_it() {
    let _guard = lock(&ENV);
    let site = Site::new(|_| HashMap::from([("/page", html(PAGE_OF_A_PLACE)), ("/big.png", picture(png([1, 2, 3, 255], 20, 10)))]));
    let (hub, _dir) = hub_for("links-hub", &site);
    let (page, lost) = (site.url("/page"), site.url("/lost"));
    assert!(!hub.settings().privacy.link_previews);
    assert_eq!(preview(&hub, page.as_str()).await, None);
    wants(&hub, true).await;
    assert!(site.paths().is_empty() && !dir().exists());

    // Two that ask at once are one for the site, and so is who asks later.
    let named = format!("{page}#there");
    let (one, other) = tokio::join!(preview(&hub, page.as_str()), preview(&hub, &named));
    let (one, other) = (one.unwrap(), other.unwrap());
    assert_eq!((one.url.as_str(), other.url.as_str()), (page.as_str(), named.as_str()));
    assert_eq!(LinkPreview { url: String::new(), ..one.clone() }, LinkPreview { url: String::new(), ..other });
    assert!(one.image.as_ref().is_some_and(|path| path.ends_with(".jpg") && Path::new(path).starts_with(dir())));
    assert_eq!(preview(&hub, page.as_str()).await.as_ref(), Some(&one));
    assert_eq!(site.paths(), ["/page", "/big.png"]);
    // What is not there is known for as long.
    for _ in 0..2 {
        assert_eq!(preview(&hub, lost.as_str()).await, None);
    }
    assert_eq!(site.paths().len(), 3);
    for address in [&page, &lost] {
        ages(address, KEPT - Duration::from_secs(60));
        preview(&hub, address.as_str()).await;
    }
    assert_eq!(site.paths().len(), 3);
    for address in [&page, &lost] {
        ages(address, KEPT + Duration::from_secs(1));
        preview(&hub, address.as_str()).await;
    }
    assert_eq!(site.paths()[3..], ["/page", "/big.png", "/lost"]);
    // Without its picture it is fetched again.
    std::fs::remove_file(one.image.unwrap()).unwrap();
    assert!(preview(&hub, page.as_str()).await.is_some_and(|preview| preview.image.is_some_and(|path| Path::new(&path).is_file())));
    assert_eq!(site.paths().len(), 8);
    assert!(lock(&hub.links.turns).is_empty());

    // What is kept is not told either once the user does not want it.
    wants(&hub, false).await;
    assert_eq!(preview(&hub, page.as_str()).await, None);
}

#[tokio::test]
async fn who_changes_their_mind_is_heard_by_what_waits() {
    let _guard = lock(&ENV);
    let site = Site::new(|_| HashMap::from([("/page", html(PAGE_OF_A_PLACE)), ("/big.png", picture(png([1, 2, 3, 255], 20, 10)))]));
    let (hub, _dir) = hub_for("links-mind", &site);
    wants(&hub, true).await;
    // As many as can be are being fetched.
    let taken = hub.links.slots.0.acquire_many(AT_ONCE as u32).await.unwrap();
    let (page, other) = (site.url("/page"), site.url("/lost"));
    let waiting: Vec<_> = [&page, &page, &other]
        .map(|url| {
            let (hub, url) = (hub.clone(), url.to_string());
            tokio::spawn(async move { preview(&hub, &url).await })
        })
        .into();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(lock(&hub.links.turns).len() == 2 && site.paths().is_empty());
    wants(&hub, false).await;
    drop(taken);
    for one in waiting {
        assert_eq!(one.await.unwrap(), None);
    }
    // Nobody was asked, and nothing says that there is nothing to see.
    assert!(site.paths().is_empty() && !note_of(&dir(), page.as_str()).exists());
    wants(&hub, true).await;
    assert!(preview(&hub, page.as_str()).await.is_some());
    assert_eq!(site.paths(), ["/page", "/big.png"]);

    // Between a page and its picture.
    let answers = Cell::new(0);
    let once = || {
        answers.set(answers.get() + 1);
        answers.get() == 1
    };
    let found = site.fetcher().look(&page, &dir(), soon(), &once).unwrap().unwrap();
    assert!(found.title.is_some() && found.image.is_none());
    assert_eq!(site.paths(), ["/page", "/big.png", "/page"]);
}

#[tokio::test]
async fn a_site_that_does_not_answer_is_asked_again_soon() {
    let _guard = lock(&ENV);
    let site = Site::new(|_| HashMap::from([("/busy", ("503 Busy".to_string(), Vec::new()))]));
    let (hub, _dir) = hub_for("links-busy", &site);
    wants(&hub, true).await;
    let busy = site.url("/busy");
    for _ in 0..2 {
        assert_eq!(preview(&hub, busy.as_str()).await, None);
    }
    assert_eq!(site.paths().len(), 1);
    ages(&busy, UNREACHED + Duration::from_secs(1));
    assert_eq!(preview(&hub, busy.as_str()).await, None);
    assert_eq!(site.paths().len(), 2);
}

#[tokio::test]
async fn the_link_of_the_demo_leads_nowhere() {
    let _guard = lock(&ENV);
    let site = Site::new(|_| HashMap::new());
    let (hub, _dir) = hub_for("links-demo", &site);
    assert!(!hub.has_demo());
    link(&hub, "demo-1", Protocol::Demo, Some(Arc::new(Fake::default())));
    assert!(hub.has_demo());
    assert_eq!(preview(&hub, EXAMPLE).await, None);
    wants(&hub, true).await;
    let card = preview(&hub, "https://example.org").await.unwrap();
    assert_eq!((card.url.as_str(), card.site.as_deref()), ("https://example.org", Some("Example")));
    assert!(card.title.is_some() && card.description.is_some());
    assert_eq!(image::image_dimensions(card.image.unwrap()).unwrap(), (640, 336));
    // Nothing is noted of it: a site of that name is fetched without the demo.
    assert!(!note_of(&dir(), EXAMPLE).exists());
}
