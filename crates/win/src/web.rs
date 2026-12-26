//! The web: only encrypted, and only from servers that are who they say they are.

use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use crate::net::{self, Talk};
pub use crate::net::{random, sha1, sha256};

/// How long a server may take for a whole answer.
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);
/// The most that is read of an answer or of one message.
pub(crate) const MOST: usize = 8 << 20;

#[derive(Clone, Default, Debug)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    /// What it is, and it.
    pub body: Option<(&'static str, String)>,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Self {
        Self { method: "GET", url: url.into(), ..Self::default() }
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self { method: "POST", url: url.into(), ..Self::default() }
    }

    pub fn with(mut self, header: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((header, value.into()));
        self
    }

    /// Names with their values, as pages send what was filled in.
    pub fn form(mut self, pairs: &[(&str, &str)]) -> Self {
        self.body = Some(("application/x-www-form-urlencoded", query(pairs)));
        self
    }

    pub fn json(mut self, text: String) -> Self {
        self.body = Some(("application/json", text));
        self
    }
}

#[derive(Clone, Default, Debug)]
pub struct Answer {
    pub status: u16,
    pub text: String,
}

pub(crate) struct Url {
    pub host: String,
    pub port: u16,
    pub path: String,
    pub encrypted: bool,
}

/// Takes an address apart. Only encrypted ones, except to this computer in a test.
fn parse(url: &str, scheme: &str) -> Option<Url> {
    let (rest, encrypted) = match url.strip_prefix(scheme) {
        Some(rest) => (rest, true),
        None => (url.strip_prefix(&scheme.replace("s://", "://")).filter(|rest| cfg!(test) && rest.starts_with("127.0.0.1:"))?, false),
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, port) = rest[..end].split_once(':').unwrap_or((&rest[..end], "443"));
    // Nothing else: what is before an @ is not where it leads.
    let plain = !host.is_empty() && host.bytes().all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c));
    let whole = rest[end..].bytes().all(|c| c.is_ascii_graphic() && c != b'#');
    let path = if rest[end..].starts_with('/') { rest[end..].to_owned() } else { format!("/{}", &rest[end..]) };
    (plain && whole).then_some(Url { host: host.into(), port: port.parse().ok()?, path, encrypted })
}

/// Asks and waits for the answer, whatever its status is.
pub fn ask(request: &Request) -> Result<Answer, String> {
    let url = parse(&request.url, "https://").ok_or("this address is not encrypted")?;
    let work = || -> Result<Answer, String> {
        let mut reply = net::send(&url, request)?;
        Ok(Answer { status: reply.status, text: String::from_utf8_lossy(&reply.read(MOST, PATIENCE, &mut |_| {})?).into_owned() })
    };
    work().map_err(|e| format!("{}: {e}", url.host))
}

/// Fetches a file of at most so many bytes. Nothing secret is sent for it, so it may be somewhere else than asked for,
/// as those at GitHub are, but always over an encrypted connection.
pub fn fetch(from: &str, most: usize, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String> {
    let mut from = from.to_owned();
    for _ in 0..5 {
        let url = parse(&from, "https://").ok_or("this address is not encrypted")?;
        let mut reply = net::send(&url, &Request::get("")).map_err(|e| format!("{}: {e}", url.host))?;
        match reply.status {
            200 => return reply.read(most, 10 * PATIENCE, got).map_err(|e| format!("{}: {e}", url.host)),
            301 | 302 | 303 | 307 | 308 => from = reply.elsewhere().ok_or_else(|| format!("{}: it does not say where the file is", url.host))?,
            status => return Err(format!("{}: the file is not there (error {status})", url.host)),
        }
    }
    Err("this address leads in circles".into())
}

/// A connection that a server says something over whenever there is something to say.
pub struct Socket(Receiver<Result<String, String>>);

impl Socket {
    pub fn open(url: &str) -> Result<Self, String> {
        let url = parse(url, "wss://").ok_or("this address is not encrypted")?;
        let mut talk = Talk::open(&url).and_then(|open| open.ok_or_else(|| "it does not want to talk".into())).map_err(|e| format!("{}: {e}", url.host))?;
        let (tell, told) = channel();
        // Waiting for a text cannot be ended from outside. Once nobody listens any more, this ends with the
        // next one, or when the system finds the connection gone.
        std::thread::spawn(move || {
            loop {
                let text = talk.next();
                let last = text.is_err();
                if tell.send(text).is_err() || last {
                    break;
                }
            }
        });
        Ok(Self(told))
    }

    /// The next text, or nothing if none comes in time. After an error there are no more.
    pub fn read(&self, patience: Duration) -> Result<Option<String>, String> {
        match self.0.recv_timeout(patience) {
            Ok(text) => text.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("the connection ended".into()),
        }
    }
}

/// Shows a page in the user's own browser. Nothing but a page: anything else would be started.
pub fn browse(url: &str) {
    if parse(url, "https://").is_some() {
        net::show(url);
    }
}

/// `text` as it goes into an address or a form.
pub fn escape(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn query(pairs: &[(&str, &str)]) -> String {
    let all: Vec<String> = pairs.iter().map(|(name, value)| format!("{name}={}", escape(value))).collect();
    all.join("&")
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread::{self, JoinHandle};
    use std::time::Instant;

    use super::*;

    /// What is asked for in one line. However its name is written, it is the same.
    fn header<'a>(asked: &'a str, name: &str) -> Option<&'a str> {
        asked.lines().filter_map(|l| l.split_once(": ")).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, value)| value)
    }

    /// A server that answers once, and gives back what it was asked.
    fn server(answer: impl FnOnce(&str, &mut TcpStream) + Send + 'static) -> (u16, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let work = move || {
            let mut client = listener.accept().unwrap().0;
            let (mut asked, mut some) = (String::new(), [0; 4096]);
            loop {
                let n = client.read(&mut some).unwrap();
                asked += std::str::from_utf8(&some[..n]).unwrap();
                let Some((head, body)) = asked.split_once("\r\n\r\n") else { continue };
                let long = header(head, "Content-Length").map_or(0, |n| n.parse().unwrap());
                if body.len() >= long {
                    break;
                }
            }
            answer(&asked, &mut client);
            asked
        };
        (port, thread::spawn(work))
    }

    #[test]
    fn an_answer_comes_whatever_its_status_is() {
        let (port, asked) = server(|_, c| c.write_all(b"HTTP/1.1 401 No\r\nContent-Length: 9\r\nSet-Cookie: a=b\r\n\r\nN\xC3\xB6, hey!").unwrap());
        let request = Request::post(format!("http://127.0.0.1:{port}/a?b=c")).with("Authorization", "Bearer x\r\nEvil: 1").form(&[("name", "a b&c"), ("ö", "")]);
        let answer = ask(&request).unwrap();
        assert_eq!((answer.status, answer.text.as_str()), (401, "Nö, hey!"));
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("POST /a?b=c HTTP/1.1\r\n") && asked.ends_with("\r\n\r\nname=a%20b%26c&ö="), "{asked}");
        assert_eq!((header(&asked, "Authorization"), header(&asked, "Content-Type"), header(&asked, "Evil")), (Some("Bearer xEvil: 1"), Some("application/x-www-form-urlencoded"), None), "{asked}");
        assert!(header(&asked, "User-Agent").unwrap().starts_with("Umbercast/"), "{asked}");
        // Not followed: the token would go along.
        let (port, _) = server(|_, c| c.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n").unwrap());
        assert_eq!(ask(&Request::get(format!("http://127.0.0.1:{port}"))).unwrap().status, 302);
        // Nobody is there.
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(ask(&Request::get(format!("http://127.0.0.1:{gone}/"))).unwrap_err(), "127.0.0.1: the connection failed");
    }

    #[test]
    fn a_file_is_fetched_from_where_it_is_said_to_be() {
        let (port, _) = server(|_, c| c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n\x00\xFFabc").unwrap());
        let (first, _) = server(move |_, c| write!(c, "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/there?a=b\r\nContent-Length: 0\r\n\r\n").unwrap());
        let mut got = 0;
        assert_eq!(fetch(&format!("http://127.0.0.1:{first}/"), 5, &mut |n| got = n).unwrap(), b"\x00\xFFabc");
        assert_eq!(got, 5);
        // Too large, not there, and sent on to where nothing is encrypted.
        let (port, _) = server(|_, c| c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n12345").unwrap());
        assert!(fetch(&format!("http://127.0.0.1:{port}/"), 4, &mut |_| {}).is_err());
        let (port, _) = server(|_, c| c.write_all(b"HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n").unwrap());
        assert_eq!(fetch(&format!("http://127.0.0.1:{port}/"), 9, &mut |_| {}).unwrap_err(), "127.0.0.1: the file is not there (error 404)");
        let (port, _) = server(|_, c| c.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://example.com/\r\nContent-Length: 0\r\n\r\n").unwrap());
        assert_eq!(fetch(&format!("http://127.0.0.1:{port}/"), 9, &mut |_| {}).unwrap_err(), "this address is not encrypted");
    }

    #[test]
    fn only_encrypted_addresses_are_taken() {
        for bad in ["http://example.com/", "https://a@b/", "https:///x", "https://a b/", "https://x/\r\nHost: y", "https://x/#a", "ftp://x", "https://x:99999/", "http://127.0.0.1.example.com:80/"] {
            assert!(parse(bad, "https://").is_none(), "{bad}");
        }
        let url = parse("https://example.com?a=b", "https://").unwrap();
        assert_eq!((url.host.as_str(), url.port, url.path.as_str(), url.encrypted), ("example.com", 443, "/?a=b", true));
        assert!(ask(&Request::get("http://example.com/")).is_err() && Socket::open("ws://example.com/").is_err());
    }

    /// Answers the call of a socket, and its riddle: <https://www.rfc-editor.org/rfc/rfc6455#section-1.3>.
    fn greet(asked: &str, c: &mut TcpStream) {
        let key = header(asked, "Sec-WebSocket-Key").unwrap();
        let hash = sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
        const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bits = |n: usize| (0..6).fold(0, |all, b| all << 1 | hash.get((n * 6 + b) / 8).map_or(0, |byte| byte >> (7 - (n * 6 + b) % 8) & 1));
        let proof: String = (0..27).map(|n| char::from(LETTERS[usize::from(bits(n))])).collect();
        write!(c, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {proof}=\r\n\r\n").unwrap();
    }

    #[test]
    fn a_socket_gives_whole_texts_until_it_ends() {
        let (port, _) = server(|asked, c| {
            greet(asked, c);
            // One whole, one in two parts, and one longer than what is read at a time.
            c.write_all(b"\x81\x05hello\x01\x03one\x80\x04 two").unwrap();
            c.write_all(&[&[0x81, 126, 0xC3, 0x50][..], &[b'x'; 50_000]].concat()).unwrap();
            c.write_all(b"\x88\x02\x03\xE8").unwrap();
            _ = c.read(&mut [0; 64]);
        });
        let socket = Socket::open(&format!("ws://127.0.0.1:{port}/ws")).unwrap();
        let read = || socket.read(Duration::from_secs(5)).map(Option::unwrap);
        assert_eq!((read().unwrap().as_str(), read().unwrap().as_str(), read().unwrap().len()), ("hello", "one two", 50_000));
        assert!(read().unwrap_err().contains("ended") && read().unwrap_err().contains("ended"));
        let (port, _) = server(|_, c| c.write_all(b"HTTP/1.1 403 No\r\nContent-Length: 0\r\n\r\n").unwrap());
        assert!(Socket::open(&format!("ws://127.0.0.1:{port}/ws")).is_err());
    }

    #[test]
    fn a_socket_that_says_nothing_keeps_nobody() {
        let (port, _) = server(|asked, c| {
            greet(asked, c);
            thread::sleep(Duration::from_secs(1));
        });
        let socket = Socket::open(&format!("ws://127.0.0.1:{port}/")).unwrap();
        let since = Instant::now();
        assert_eq!(socket.read(Duration::from_millis(100)), Ok(None));
        assert!(since.elapsed() < Duration::from_millis(500), "{:?}", since.elapsed());
    }

    #[test]
    fn hashes_and_escapes_are_as_others_make_them() {
        assert_eq!(sha256(b"abc")[..4], [0xBA, 0x78, 0x16, 0xBF]);
        assert_ne!(random(), random());
        assert_eq!(escape("a b/ñ~"), "a%20b%2F%C3%B1~");
    }

    #[test]
    #[ignore = "needs the internet"]
    fn a_server_that_is_not_who_it_says_gets_nothing() {
        for host in ["expired.badssl.com", "wrong.host.badssl.com", "self-signed.badssl.com"] {
            let why = ask(&Request::get(format!("https://{host}/"))).unwrap_err();
            assert!(why.contains("not safe"), "{why}");
        }
        assert_eq!(ask(&Request::get("https://ingest.twitch.tv/ingests")).unwrap().status, 200);
    }
}
