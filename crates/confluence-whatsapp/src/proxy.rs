//! The way out through a proxy, for the connection and for files. Whoever set
//! one does not want the network to see where they are: whatever goes wrong
//! with it is an error, and never a connection without it. Host names are
//! looked up by the proxy for the same reason.
//!
//! An address holds a password. It has no `Debug` and is in no log line and no
//! error.

use std::io::{Error, ErrorKind};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use confluence_core::backend::Refused;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use whatsapp_rust::http::UreqHttpClient;
use whatsapp_rust::transport::{BoxedStream, StreamDialer, TokioTransportError};

use crate::texts;

/// The library gives a connection up after 20 seconds, without saying why.
/// This is over before.
const PATIENCE: Duration = Duration::from_secs(12);
/// What the library's own client allows for connecting.
const FILE_PATIENCE: Duration = Duration::from_secs(10);
/// Longest answer of an HTTP proxy before the tunnel begins.
const MAX_ANSWER: usize = 8 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
enum Kind {
    Socks,
    Http,
}

/// The name and password a proxy asks for.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub struct Login {
    user: String,
    password: String,
}

/// Where a proxy is and how it is spoken to.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub struct Proxy {
    kind: Kind,
    host: String,
    port: u16,
    login: Option<Login>,
}

/// Undoes the percent signs of a name or a password. One that means nothing
/// is part of the password.
fn unescape(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|b| char::from(*b).to_digit(16));
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

impl Proxy {
    /// Reads "socks5://user:password@host:port" or the same with "http://".
    pub fn parse(address: &str) -> Result<Self> {
        Self::read(address.trim()).ok_or_else(|| Refused(texts::PROXY_INVALID.into()).into())
    }

    fn read(address: &str) -> Option<Self> {
        let (scheme, rest) = address.split_once("://")?;
        let (kind, usual) = match scheme.to_ascii_lowercase().as_str() {
            "socks5" => (Kind::Socks, 1080),
            "http" => (Kind::Http, 80),
            _ => return None,
        };
        // The last one: a password may hold the sign as well.
        let (login, place) = match rest.rsplit_once('@') {
            Some((login, place)) => (Some(login), place),
            None => (None, rest),
        };
        let place = place.strip_suffix('/').unwrap_or(place);
        let (host, port) = match place.strip_prefix('[') {
            Some(v6) => {
                let (host, port) = v6.split_once(']')?;
                host.parse::<Ipv6Addr>().ok()?;
                (host, if port.is_empty() { None } else { Some(port.strip_prefix(':')?) })
            }
            None => match place.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (place, None),
            },
        };
        let plain = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':');
        if host.is_empty() || host.len() > 255 || !host.chars().all(plain) {
            return None;
        }
        let port = port.map_or(Some(usual), |p| p.parse().ok().filter(|p| *p > 0))?;
        let login = match login {
            Some(login) => {
                let (user, password) = login.split_once(':').unwrap_or((login, ""));
                let login = Login { user: unescape(user)?, password: unescape(password)? };
                let fits = match kind {
                    // Each has one byte for its length.
                    Kind::Socks => login.user.len() <= 255 && login.password.len() <= 255,
                    // The first colon is where the password begins.
                    Kind::Http => !login.user.contains(':'),
                };
                Some(login).filter(|l| fits && !l.user.is_empty())?.into()
            }
            None => None,
        };
        Some(Proxy { kind, host: host.to_string(), port, login })
    }

    /// Asks the proxy, whose stream this is, for a way to a host.
    async fn tunnel<S: AsyncRead + AsyncWrite + Unpin>(&self, stream: &mut S, host: &str, port: u16) -> Result<(), Error> {
        match self.kind {
            Kind::Socks => {
                socks_greeting(stream, self.login.as_ref()).await?;
                socks_connect(stream, host, port).await
            }
            Kind::Http => http_connect(stream, self.login.as_ref(), host, port).await,
        }
    }

    async fn reach(&self, host: &str, port: u16) -> Result<TcpStream, Error> {
        let way = async {
            let mut stream = TcpStream::connect((self.host.as_str(), self.port)).await?;
            stream.set_nodelay(true)?;
            self.tunnel(&mut stream, host, port).await?;
            Ok(stream)
        };
        tokio::time::timeout(PATIENCE, way).await.unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
    }

    /// The client that uploads and downloads files, by the same way.
    pub fn files(&self) -> Result<UreqHttpClient> {
        // With "h" the names are left to the proxy.
        let kind = match self.kind {
            Kind::Socks => ureq::ProxyProtocol::Socks5h,
            Kind::Http => ureq::ProxyProtocol::Http,
        };
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let mut proxy = ureq::Proxy::builder(kind).host(&host).port(self.port);
        if let Some(login) = &self.login {
            proxy = proxy.username(&login.user).password(&login.password);
        }
        // Its error could name the address.
        let proxy = proxy.build().map_err(|_| Refused(texts::PROXY_INVALID.into()))?;
        let agent = ureq::Agent::config_builder()
            .proxy(Some(proxy))
            .input_buffer_size(16 * 1024)
            .output_buffer_size(16 * 1024)
            .max_idle_connections(3)
            .max_idle_connections_per_host(2)
            .timeout_connect(Some(FILE_PATIENCE))
            .tls_config(UreqHttpClient::tls_config_builder().build())
            .build()
            .new_agent();
        Ok(UreqHttpClient::with_agent(agent))
    }

    /// The dialer of the connection. `failed` hears the sentence for the user
    /// each time the proxy does not let it through: the library tries again
    /// by itself and tells nobody.
    pub fn dialer(self, failed: impl Fn(&'static str) + Send + Sync + 'static) -> Dialer {
        Dialer { proxy: self, failed: Box::new(failed) }
    }
}

pub struct Dialer {
    proxy: Proxy,
    failed: Box<dyn Fn(&'static str) + Send + Sync>,
}

#[async_trait]
impl StreamDialer for Dialer {
    async fn dial(&self, host: &str, port: u16) -> Result<BoxedStream, TokioTransportError> {
        match self.proxy.reach(host, port).await {
            Ok(stream) => Ok(Box::new(stream)),
            Err(e) => {
                log::warn!("[whatsapp] no way through the proxy: {e}");
                (self.failed)(match e.kind() {
                    ErrorKind::PermissionDenied => texts::PROXY_REFUSED,
                    _ => texts::PROXY_SILENT,
                });
                Err(e.into())
            }
        }
    }
}

/// The proxy is there and said no, or is something else.
fn refused(why: impl Into<String>) -> Error {
    Error::new(ErrorKind::PermissionDenied, why.into())
}

/// The start of every talk with a SOCKS5 proxy: agrees on how to say who we
/// are, and says it.
pub async fn socks_greeting<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    login: Option<&Login>,
) -> Result<(), Error> {
    const NOBODY: u8 = 0;
    const PASSWORD: u8 = 2;
    let offered: &[u8] = if login.is_some() { &[5, 2, NOBODY, PASSWORD] } else { &[5, 1, NOBODY] };
    stream.write_all(offered).await?;
    let mut answer = [0; 2];
    stream.read_exact(&mut answer).await?;
    match (answer, login) {
        ([5, NOBODY], _) => Ok(()),
        ([5, PASSWORD], Some(login)) => {
            let mut say = vec![1];
            for word in [&login.user, &login.password] {
                say.push(u8::try_from(word.len()).map_err(|_| refused("the name or the password is too long"))?);
                say.extend(word.as_bytes());
            }
            stream.write_all(&say).await?;
            stream.read_exact(&mut answer).await?;
            if answer[1] == 0 { Ok(()) } else { Err(refused("the proxy does not know this name and password")) }
        }
        ([5, _], _) => Err(refused("the proxy wants to know who we are in another way")),
        _ => Err(refused("this is not a SOCKS5 proxy")),
    }
}

/// Asks a SOCKS5 proxy, after the greeting, for a connection to a host.
async fn socks_connect<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S, host: &str, port: u16) -> Result<(), Error> {
    const V4: u8 = 1;
    const NAME: u8 = 3;
    const V6: u8 = 4;
    let mut ask = vec![5, 1, 0];
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        ask.push(V4);
        ask.extend(v4.octets());
    } else if let Ok(v6) = host.parse::<Ipv6Addr>() {
        ask.push(V6);
        ask.extend(v6.octets());
    } else {
        ask.extend([NAME, u8::try_from(host.len()).map_err(|_| refused("the name of the host is too long"))?]);
        ask.extend(host.as_bytes());
    }
    ask.extend(port.to_be_bytes());
    stream.write_all(&ask).await?;

    let mut answer = [0; 4];
    stream.read_exact(&mut answer).await?;
    if answer[0] != 5 || answer[1] != 0 {
        return Err(refused(format!("the proxy answered {}", answer[1])));
    }
    // Where the connection leaves from. It has to be read to get past it.
    let length = match answer[3] {
        V4 => 4,
        V6 => 16,
        NAME => stream.read_u8().await?.into(),
        _ => return Err(refused("the proxy gave an answer without sense")),
    };
    let mut from = vec![0; length + 2];
    stream.read_exact(&mut from).await?;
    Ok(())
}

async fn http_connect<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    login: Option<&Login>,
    host: &str,
    port: u16,
) -> Result<(), Error> {
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let mut ask = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if let Some(login) = login {
        let word = BASE64.encode(format!("{}:{}", login.user, login.password));
        ask += &format!("Proxy-Authorization: Basic {word}\r\n");
    }
    ask += "\r\n";
    stream.write_all(ask.as_bytes()).await?;

    // Byte by byte: what follows the empty line is the host's already.
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() == MAX_ANSWER {
            return Err(refused("this is not an HTTP proxy"));
        }
        answer.push(stream.read_u8().await?);
    }
    let line = String::from_utf8_lossy(&answer);
    let mut words = line.split_whitespace();
    let http = words.next().is_some_and(|w| w.starts_with("HTTP/1."));
    match words.next().and_then(|code| code.parse::<u16>().ok()) {
        Some(200..=299) if http => Ok(()),
        Some(code) if http => Err(refused(format!("the proxy answered {code}"))),
        _ => Err(refused("this is not an HTTP proxy")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;
    use whatsapp_rust::http::{HttpClient, HttpRequest};

    use super::*;
    use crate::shared::lock;

    /// A name nobody can look up: only the proxy hears it.
    const HOST: &str = "chat.invalid";

    /// Something that listens on this machine, once.
    async fn listener<T, F>(talk: impl FnOnce(TcpStream) -> F + Send + 'static) -> (u16, JoinHandle<T>)
    where
        T: Send + 'static,
        F: Future<Output = T> + Send,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        (port, tokio::spawn(async move { talk(listener.accept().await.unwrap().0).await }))
    }

    /// Reads what is expected and answers it.
    async fn turn(stream: &mut TcpStream, expected: &[u8], answer: &[u8]) {
        let mut got = vec![0; expected.len()];
        stream.read_exact(&mut got).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&got), String::from_utf8_lossy(expected));
        stream.write_all(answer).await.unwrap();
    }

    fn asked(host: &str, port: u16) -> Vec<u8> {
        [&[5, 1, 0, 3, host.len() as u8], host.as_bytes(), &port.to_be_bytes()].concat()
    }

    const LET_IN: [u8; 10] = [5, 0, 0, 1, 127, 0, 0, 1, 0, 80];

    type Dialed = Result<BoxedStream, TokioTransportError>;

    /// Goes through the proxy, and what the user is told when that fails.
    async fn dial(address: &str, host: &str, port: u16) -> (Dialed, Vec<&'static str>) {
        let told = Arc::new(Mutex::new(Vec::new()));
        let listener = told.clone();
        let dialer = Proxy::parse(address).unwrap().dialer(move |why| lock(&listener).push(why));
        let stream = dialer.dial(host, port).await;
        let told = lock(&told).clone();
        (stream, told)
    }

    /// What comes through the tunnel once it is there.
    async fn hears_the_host(stream: Dialed) {
        let mut stream = stream.unwrap_or_else(|e| panic!("{e}"));
        let mut got = [0; 5];
        stream.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello");
    }

    #[tokio::test]
    async fn socks_greeting_and_name() {
        let (port, proxy) = listener(|mut s| async move {
            turn(&mut s, &[5, 1, 0], &[5, 0]).await;
            // The host may begin to speak in the same breath.
            turn(&mut s, &asked(HOST, 443), &[&LET_IN[..], b"hello"].concat()).await;
        })
        .await;
        let (stream, told) = dial(&format!("socks5://127.0.0.1:{port}"), HOST, 443).await;
        hears_the_host(stream).await;
        assert!(told.is_empty());
        proxy.await.unwrap();
    }

    #[tokio::test]
    async fn socks_with_a_password() {
        let (port, proxy) = listener(|mut s| async move {
            turn(&mut s, &[5, 2, 0, 2], &[5, 2]).await;
            turn(&mut s, b"\x01\x03ana\x05p@s:s", &[1, 0]).await;
            // This one tells where it leaves from by its name.
            turn(&mut s, &asked(HOST, 443), b"\x05\0\0\x03\x04exit\x01\xbbhello").await;
        })
        .await;
        hears_the_host(dial(&format!("socks5://ana:p%40s:s@127.0.0.1:{port}"), HOST, 443).await.0).await;
        proxy.await.unwrap();

        let (port, proxy) = listener(|mut s| async move {
            turn(&mut s, &[5, 2, 0, 2], &[5, 2]).await;
            turn(&mut s, b"\x01\x03ana\x05wrong", &[1, 1]).await;
            s.read(&mut [0]).await.unwrap()
        })
        .await;
        let (stream, told) = dial(&format!("socks5://ana:wrong@127.0.0.1:{port}"), HOST, 443).await;
        let why = stream.err().unwrap().to_string();
        assert!(!why.contains("ana") && !why.contains("wrong"), "{why}");
        // Nothing more was asked of it.
        assert_eq!((told, proxy.await.unwrap()), (vec!["The proxy refused the connection"], 0));
    }

    #[tokio::test]
    async fn connect_over_http() {
        let (port, proxy) = listener(|mut s| async move {
            let ask = "CONNECT chat.invalid:443 HTTP/1.1\r\nHost: chat.invalid:443\r\n\r\n";
            turn(&mut s, ask.as_bytes(), b"HTTP/1.1 200 Connection established\r\nVia: x\r\n\r\nhello").await;
        })
        .await;
        hears_the_host(dial(&format!("http://127.0.0.1:{port}/"), HOST, 443).await.0).await;
        proxy.await.unwrap();

        let (port, proxy) = listener(|mut s| async move {
            let ask = "CONNECT chat.invalid:443 HTTP/1.1\r\nHost: chat.invalid:443\r\nProxy-Authorization: Basic YW5hOnA=\r\n\r\n";
            turn(&mut s, ask.as_bytes(), b"HTTP/1.0 200\r\n\r\nhello").await;
        })
        .await;
        hears_the_host(dial(&format!("http://ana:p@127.0.0.1:{port}"), HOST, 443).await.0).await;
        proxy.await.unwrap();
    }

    #[tokio::test]
    async fn a_refusal_is_an_error_and_not_a_direct_connection() {
        // The host itself listens: whoever went around the proxy gets there.
        let host = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let there = host.local_addr().unwrap().port();
        let answers: [(&str, &[u8]); 5] = [
            ("socks5", &[5, 0xff]),
            ("socks5", &[5, 0, 5, 2, 0, 1, 0, 0, 0, 0, 0, 0]),
            ("socks5", b"HTTP/1.1 400 Bad Request\r\n\r\n"),
            ("http", b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n"),
            ("http", b"SSH-2.0-OpenSSH\r\n\r\n"),
        ];
        for (kind, answer) in answers {
            let (port, proxy) = listener(move |mut s| async move {
                s.write_all(answer).await.unwrap();
                // Until the other side leaves.
                let _ = s.read_to_end(&mut Vec::new()).await;
            })
            .await;
            let (stream, told) = dial(&format!("{kind}://127.0.0.1:{port}"), "127.0.0.1", there).await;
            assert!(stream.is_err(), "{kind}");
            assert_eq!(told, ["The proxy refused the connection"]);
            proxy.await.unwrap();
        }
        // Nobody there at all.
        let gone = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let (stream, told) = dial(&format!("socks5://127.0.0.1:{gone}"), "127.0.0.1", there).await;
        assert!(stream.is_err());
        assert_eq!(told, ["The proxy does not answer"]);
        assert!(tokio::time::timeout(Duration::from_millis(50), host.accept()).await.is_err());
    }

    #[test]
    fn an_address_is_checked() {
        let login = |user: &str, password: &str| Some(Login { user: user.into(), password: password.into() });
        let good = [
            ("socks5://proxy.example:9050", (Kind::Socks, "proxy.example", 9050, None)),
            ("  SOCKS5://127.0.0.1 ", (Kind::Socks, "127.0.0.1", 1080, None)),
            ("http://proxy:3128/", (Kind::Http, "proxy", 3128, None)),
            ("http://proxy", (Kind::Http, "proxy", 80, None)),
            ("socks5://ana:a%20b@[::1]:1080", (Kind::Socks, "::1", 1080, login("ana", "a b"))),
            ("socks5://ana@host:1", (Kind::Socks, "host", 1, login("ana", ""))),
            ("http://ana:50%@x@host:1", (Kind::Http, "host", 1, login("ana", "50%@x"))),
        ];
        for (address, (kind, host, port, login)) in good {
            let proxy = Proxy::parse(address).unwrap();
            assert_eq!(proxy, Proxy { kind, host: host.into(), port, login }, "{address}");
            assert!(proxy.files().is_ok(), "{address}");
        }
        let long = format!("socks5://{}@host:1", "x".repeat(256));
        let bad = [
            "",
            "host:1080",
            "socks4://host:1080",
            "https://host:1080",
            "socks5://",
            "socks5://:1080",
            "socks5://host:0",
            "socks5://host:70000",
            "socks5://host:port",
            "socks5://ho st:1080",
            "socks5://host:1080/path",
            "socks5://::1",
            "socks5://[host]:1",
            "socks5://[::1]1",
            "socks5://:secret@host:1",
            "http://a%3Ab:secret@host:1",
            &long,
        ];
        for address in bad {
            let why = Proxy::parse(address).err().unwrap_or_else(|| panic!("{address}"));
            assert_eq!(why.downcast::<Refused>().unwrap().0, "This proxy address is not valid");
        }
    }

    #[tokio::test]
    async fn files_go_the_same_way() {
        let (port, proxy) = listener(|mut s| async move {
            // This client offers the same in another order.
            turn(&mut s, &[5, 2, 2, 0], &[5, 2]).await;
            turn(&mut s, b"\x01\x03ana\x03p@s", &[1, 0]).await;
            turn(&mut s, &asked("files.invalid", 80), &LET_IN).await;
            turn(&mut s, b"GET /a HTTP/1.1\r\n", b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello").await;
        })
        .await;
        let files = Proxy::parse(&format!("socks5://ana:p%40s@127.0.0.1:{port}")).unwrap().files().unwrap();
        let answer = files.execute(HttpRequest::get("http://files.invalid/a")).await.unwrap();
        assert_eq!((answer.status_code, &answer.body[..]), (200, &b"hello"[..]));
        proxy.await.unwrap();
    }
}
