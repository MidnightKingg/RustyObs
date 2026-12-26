//! The web, through OpenSSL or, on a Mac, what macOS has for it, and the certificates that the system trusts.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use sha1::Sha1;
use sha2::{Digest, Sha256};
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{HandshakeError, Message, WebSocket};
use ureq::http::{HeaderValue, StatusCode, header};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body, Proxy};

use crate::web::{MOST, PATIENCE, Request, Url};

const AGENT: &str = concat!("Umbercast/", env!("CARGO_PKG_VERSION"));
const UNSAFE: &str = "the connection is not safe, so nothing was sent";
const SILENT: &str = "it does not answer";
const FAILED: &str = "the connection failed";

/// The one that all requests are made with. It keeps no cookies and no copies, and sends nothing on to where an answer
/// points: that would take a token along to who knows where.
fn agent() -> &'static Agent {
    static AGENTS: OnceLock<Agent> = OnceLock::new();
    AGENTS.get_or_init(|| {
        let some = |seconds| Some(Duration::from_secs(seconds));
        Agent::config_builder()
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
            .https_only(!cfg!(test))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent(AGENT)
            .timeout_resolve(some(10))
            .timeout_connect(some(10))
            .timeout_send_request(some(20))
            .timeout_send_body(some(20))
            .timeout_recv_response(some(20))
            .timeout_recv_body(Some(10 * PATIENCE))
            .build()
            .new_agent()
    })
}

/// Whether this says that somebody else could listen, or answer instead.
#[cfg(target_os = "linux")]
fn is_unsafe(e: &(dyn std::error::Error + 'static)) -> bool {
    e.is::<native_tls::Error>() || e.is::<openssl::ssl::Error>() || e.is::<openssl::error::ErrorStack>()
}

#[cfg(target_os = "macos")]
fn is_unsafe(e: &(dyn std::error::Error + 'static)) -> bool {
    e.is::<native_tls::Error>() || e.is::<security_framework::base::Error>()
}

/// What went wrong.
fn why(e: ureq::Error) -> String {
    use ureq::Error;
    let deepest = |e: &io::Error| {
        let mut inner: Option<&(dyn std::error::Error + 'static)> = e.get_ref().map(|e| e as _);
        while let Some(e) = inner {
            if is_unsafe(e) {
                return true;
            }
            inner = e.source();
        }
        false
    };
    match e {
        Error::HostNotFound => "it cannot be found. Is there a connection to the internet?".into(),
        Error::Timeout(_) => SILENT.into(),
        Error::Tls(_) | Error::NativeTls(_) => UNSAFE.into(),
        Error::Io(e) if deepest(&e) => UNSAFE.into(),
        Error::Io(_) | Error::ConnectionFailed => FAILED.into(),
        e => e.to_string(),
    }
}

/// An answer that has begun to come.
pub struct Reply {
    pub status: u16,
    location: Option<String>,
    body: Body,
}

pub fn send(url: &Url, request: &Request) -> Result<Reply, String> {
    let there = format!("{}://{}:{}{}", if url.encrypted { "https" } else { "http" }, url.host, url.port, url.path);
    let mut new = ureq::http::Request::builder().method(if request.method.is_empty() { "GET" } else { request.method }).uri(there);
    let kind = request.body.as_ref().map(|(kind, _)| ("Content-Type", (*kind).to_owned()));
    for (name, value) in request.headers.iter().chain(&kind) {
        // A line of its own would be another header.
        let value = HeaderValue::from_bytes(value.replace(['\r', '\n', '\0'], "").as_bytes()).map_err(|e| e.to_string())?;
        new = new.header(*name, value);
    }
    let answer = match &request.body {
        Some((_, text)) => agent().run(new.body(text.as_str()).map_err(|e| e.to_string())?),
        None => agent().run(new.body(()).map_err(|e| e.to_string())?),
    };
    let answer = answer.map_err(why)?;
    let location = answer.headers().get(header::LOCATION).and_then(|l| l.to_str().ok()).map(str::to_owned);
    Ok(Reply { status: answer.status().as_u16(), location, body: answer.into_body() })
}

impl Reply {
    /// At most so many bytes, in at most so long. `got` is told how many there are.
    pub fn read(&mut self, most: usize, patience: Duration, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String> {
        let until = Instant::now() + patience;
        let (mut from, mut bytes, mut some) = (self.body.as_reader(), Vec::new(), vec![0u8; 16384]);
        loop {
            let read = from.read(&mut some).map_err(|e| why(e.into()))?;
            if read == 0 {
                return Ok(bytes);
            }
            bytes.extend_from_slice(&some[..read]);
            got(bytes.len());
            if bytes.len() > most || Instant::now() > until {
                return Err(SILENT.into());
            }
        }
    }

    /// Where it sends whoever asked.
    pub fn elsewhere(&self) -> Option<String> {
        self.location.clone()
    }
}

/// How long nothing may come before the server is asked whether it is still there.
const QUIET: Duration = Duration::from_secs(30);

/// A WebSocket.
pub struct Talk {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    asked: bool,
}

/// A connection to it, through the user's proxy if there is one.
fn connect(url: &Url) -> Result<TcpStream, String> {
    let proxy = if url.encrypted { Proxy::try_from_env() } else { None };
    let (host, port) = proxy.as_ref().map_or((url.host.as_str(), url.port), |p| (p.host(), p.port()));
    let all = (host, port).to_socket_addrs().map_err(|_| "it cannot be found. Is there a connection to the internet?")?;
    let mut stream = all.into_iter().find_map(|at| TcpStream::connect_timeout(&at, Duration::from_secs(10)).ok()).ok_or(FAILED)?;
    let work = |stream: &mut TcpStream| -> io::Result<bool> {
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        stream.set_write_timeout(Some(Duration::from_secs(20)))?;
        stream.set_nodelay(true)?;
        if proxy.is_none() {
            return Ok(true);
        }
        write!(stream, "CONNECT {0}:{1} HTTP/1.1\r\nHost: {0}:{1}\r\n\r\n", url.host, url.port)?;
        // One at a time: what comes after the head is no longer the proxy's.
        let (mut head, mut one) = (Vec::new(), [0]);
        while !head.ends_with(b"\r\n\r\n") && head.len() < 8192 {
            stream.read_exact(&mut one)?;
            head.push(one[0]);
        }
        Ok(head.starts_with(b"HTTP/1.1 200") || head.starts_with(b"HTTP/1.0 200"))
    };
    if work(&mut stream).map_err(|_| FAILED)? { Ok(stream) } else { Err("the proxy does not let it through".into()) }
}

impl Talk {
    /// Nothing if the server wants none.
    pub fn open(url: &Url) -> Result<Option<Self>, String> {
        let there = format!("{}://{}:{}{}", if url.encrypted { "wss" } else { "ws" }, url.host, url.port, url.path);
        let mut request = there.into_client_request().map_err(|e| e.to_string())?;
        request.headers_mut().insert(header::USER_AGENT, HeaderValue::from_static(AGENT));
        let limits = WebSocketConfig::default().max_message_size(Some(MOST)).max_frame_size(Some(MOST));
        match tungstenite::client_tls_with_config(request, connect(url)?, Some(limits), None) {
            Ok((socket, answer)) if answer.status() == StatusCode::SWITCHING_PROTOCOLS => {
                let stream = match socket.get_ref() {
                    MaybeTlsStream::Plain(stream) => stream,
                    MaybeTlsStream::NativeTls(stream) => stream.get_ref(),
                    _ => return Err(FAILED.into()),
                };
                stream.set_read_timeout(Some(QUIET)).map_err(|_| FAILED)?;
                Ok(Some(Self { socket, asked: false }))
            }
            Ok(_) | Err(HandshakeError::Failure(tungstenite::Error::Http(_))) => Ok(None),
            Err(HandshakeError::Failure(tungstenite::Error::Tls(_))) => Err(UNSAFE.into()),
            Err(HandshakeError::Failure(tungstenite::Error::Io(_))) => Err(FAILED.into()),
            Err(HandshakeError::Failure(e)) => Err(e.to_string()),
            Err(HandshakeError::Interrupted(_)) => Err(SILENT.into()),
        }
    }

    /// Waits for the next text.
    pub fn next(&mut self) -> Result<String, String> {
        use tungstenite::Error;
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => {
                    self.asked = false;
                    return Ok(text.as_str().to_owned());
                }
                Ok(Message::Close(_)) | Err(Error::ConnectionClosed | Error::AlreadyClosed) => return Err("the server ended the connection".into()),
                Ok(_) => self.asked = false,
                Err(Error::Io(e)) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if std::mem::replace(&mut self.asked, true) || self.socket.send(Message::Ping(Default::default())).is_err() {
                        return Err(SILENT.into());
                    }
                }
                Err(Error::Capacity(_)) => return Err("the server says too much".into()),
                Err(_) => return Err(FAILED.into()),
            }
        }
    }
}

/// Has the desktop open something: a page in the user's browser, a folder in the file manager.
pub(crate) fn show(what: impl AsRef<std::ffi::OsStr>) {
    let begun = Command::new(if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" }).arg(what).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    // Somebody has to take note of its end, or it stays in the list of processes.
    _ = begun.map(|mut child| std::thread::spawn(move || child.wait()));
}

/// 32 bytes that nobody can guess.
pub fn random() -> [u8; 32] {
    crate::secret::random().expect("the system has no random numbers")
}

/// Only for the beginning of a WebSocket, which wants it: it keeps no secret.
pub fn sha1(bytes: &[u8]) -> [u8; 20] {
    Sha1::digest(bytes).into()
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
