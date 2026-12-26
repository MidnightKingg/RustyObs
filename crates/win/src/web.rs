//! The web, through Windows: it encrypts, checks that a server is who it says it is, and knows the user's proxy.

use std::ffi::c_void;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

/// How long a server may take for a whole answer.
const PATIENCE: Duration = Duration::from_secs(60);
/// The most that is read of an answer or of one message.
const MOST: usize = 8 << 20;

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

/// One of Windows' numbers for something that is open.
struct Handle(*mut c_void);

// They may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() { Err(Error::from_thread()) } else { Ok(Self(raw)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

struct Url {
    host: String,
    port: u16,
    path: String,
    encrypted: bool,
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

/// The one that all requests are part of. It keeps no cookies and no copies.
fn session() -> Result<&'static Handle> {
    static SESSION: std::sync::OnceLock<Handle> = std::sync::OnceLock::new();
    if let Some(session) = SESSION.get() {
        return Ok(session);
    }
    let agent = HSTRING::from(concat!("Umbercast/", env!("CARGO_PKG_VERSION")));
    let made = unsafe {
        let made = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(made.0, 10_000, 10_000, 20_000, 20_000)?;
        WinHttpSetOption(Some(made.0), WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, Some(&20_000u32.to_ne_bytes()))?;
        made
    };
    Ok(SESSION.get_or_init(|| made))
}

/// The request, the connection it needs for as long as it is used, and the status of the answer.
fn send(url: &Url, request: &Request, socket: bool) -> Result<(Handle, Handle, u16)> {
    let mut headers = String::new();
    let kind = request.body.as_ref().map(|(kind, _)| ("Content-Type", (*kind).to_owned()));
    for (name, value) in request.headers.iter().chain(&kind) {
        // A line of its own would be another header.
        headers += &format!("{name}: {}\r\n", value.replace(['\r', '\n', '\0'], ""));
    }
    let headers: Vec<u16> = headers.encode_utf16().collect();
    let body = request.body.as_ref().map_or("", |(_, text)| text);
    unsafe {
        let there = Handle::new(WinHttpConnect(session()?.0, &HSTRING::from(&url.host), url.port, 0))?;
        let flags = if url.encrypted { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let method = if request.method.is_empty() { "GET" } else { request.method };
        let asked = Handle::new(WinHttpOpenRequest(there.0, &HSTRING::from(method), &HSTRING::from(&url.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
        // Being sent on would take a token along to who knows where, and nobody gets the user's Windows account.
        let without = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION;
        WinHttpSetOption(Some(asked.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&without.to_ne_bytes()))?;
        if socket {
            WinHttpSetOption(Some(asked.0), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None)?;
        }
        let headers = (!headers.is_empty()).then_some(&headers[..]);
        WinHttpSendRequest(asked.0, headers, Some(body.as_ptr().cast()), body.len() as u32, body.len() as u32, 0)?;
        WinHttpReceiveResponse(asked.0, std::ptr::null_mut())?;
        let (mut status, mut long) = (0u32, 4);
        WinHttpQueryHeaders(asked.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some((&raw mut status).cast()), &mut long, std::ptr::null_mut())?;
        Ok((asked, there, status as u16))
    }
}

/// What went wrong. Windows has no words for what is about the web.
fn why(e: &Error) -> String {
    match e.code().0 as u32 & 0xFFFF {
        12002 => "it does not answer".into(),
        12007 => "it cannot be found. Is there a connection to the internet?".into(),
        12029 | 12030 | 12152 => "the connection failed".into(),
        12157 | 12175 => "the connection is not safe, so nothing was sent".into(),
        _ => crate::say(e),
    }
}

/// Reads what is answered: at most so many bytes, in at most so long. `got` is told how many there are.
fn read(asked: &Handle, most: usize, patience: Duration, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>> {
    let until = Instant::now() + patience;
    let (mut bytes, mut some) = (Vec::new(), vec![0u8; 16384]);
    loop {
        let mut read = 0;
        unsafe { WinHttpReadData(asked.0, some.as_mut_ptr().cast(), some.len() as u32, &mut read)? };
        if read == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&some[..read as usize]);
        got(bytes.len());
        if bytes.len() > most || Instant::now() > until {
            return Err(Error::from_hresult(windows::Win32::Foundation::WIN32_ERROR(ERROR_WINHTTP_TIMEOUT).to_hresult()));
        }
    }
}

/// Asks and waits for the answer, whatever its status is.
pub fn ask(request: &Request) -> std::result::Result<Answer, String> {
    let url = parse(&request.url, "https://").ok_or("this address is not encrypted")?;
    let work = || -> Result<Answer> {
        let (asked, _there, status) = send(&url, request, false)?;
        Ok(Answer { status, text: String::from_utf8_lossy(&read(&asked, MOST, PATIENCE, &mut |_| {})?).into_owned() })
    };
    work().map_err(|e| format!("{}: {}", url.host, why(&e)))
}

/// Where an answer sends whoever asked.
fn elsewhere(asked: &Handle) -> Option<String> {
    let mut place = vec![0u16; 8192];
    let mut long = size_of_val(&place[..]) as u32;
    unsafe { WinHttpQueryHeaders(asked.0, WINHTTP_QUERY_LOCATION, PCWSTR::null(), Some(place.as_mut_ptr().cast()), &mut long, std::ptr::null_mut()) }.ok()?;
    Some(crate::narrow(&place))
}

/// Fetches a file of at most so many bytes. Nothing secret is sent for it, so it may be somewhere else than asked for,
/// as those at GitHub are, but always over an encrypted connection.
pub fn fetch(from: &str, most: usize, got: &mut dyn FnMut(usize)) -> std::result::Result<Vec<u8>, String> {
    let mut from = from.to_owned();
    for _ in 0..5 {
        let url = parse(&from, "https://").ok_or("this address is not encrypted")?;
        let (asked, _there, status) = send(&url, &Request::get(""), false).map_err(|e| format!("{}: {}", url.host, why(&e)))?;
        match status {
            200 => return read(&asked, most, 10 * PATIENCE, got).map_err(|e| format!("{}: {}", url.host, why(&e))),
            301 | 302 | 303 | 307 | 308 => from = elsewhere(&asked).ok_or_else(|| format!("{}: it does not say where the file is", url.host))?,
            _ => return Err(format!("{}: the file is not there (error {status})", url.host)),
        }
    }
    Err("this address leads in circles".into())
}

/// A connection that a server says something over whenever there is something to say.
pub struct Socket(Receiver<std::result::Result<String, String>>);

impl Socket {
    pub fn open(url: &str) -> std::result::Result<Self, String> {
        let url = parse(url, "wss://").ok_or("this address is not encrypted")?;
        let work = || -> Result<Option<(Handle, Handle)>> {
            let (asked, there, status) = send(&url, &Request::get(""), true)?;
            Ok(if status == 101 { Some((Handle::new(unsafe { WinHttpWebSocketCompleteUpgrade(asked.0, None) })?, there)) } else { None })
        };
        let (socket, there) = match work() {
            Ok(open) => open.ok_or_else(|| format!("{}: it does not want to talk", url.host))?,
            Err(e) => return Err(format!("{}: {}", url.host, why(&e))),
        };
        let (tell, told) = channel();
        // Waiting for a text cannot be ended from outside. Once nobody listens any more, this ends with the
        // next one, or when Windows finds the connection gone.
        std::thread::spawn(move || {
            let _there = there;
            loop {
                let text = next(&socket);
                let last = text.is_err();
                if tell.send(text).is_err() || last {
                    break;
                }
            }
        });
        Ok(Self(told))
    }

    /// The next text, or nothing if none comes in time. After an error there are no more.
    pub fn read(&self, patience: Duration) -> std::result::Result<Option<String>, String> {
        match self.0.recv_timeout(patience) {
            Ok(text) => text.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("the connection ended".into()),
        }
    }
}

fn next(socket: &Handle) -> std::result::Result<String, String> {
    let (mut bytes, mut some) = (Vec::new(), vec![0u8; 16384]);
    loop {
        let (mut read, mut kind) = (0, WINHTTP_WEB_SOCKET_BUFFER_TYPE::default());
        let code = unsafe { WinHttpWebSocketReceive(socket.0, some.as_mut_ptr().cast(), some.len() as u32, &mut read, &mut kind) };
        if code != 0 {
            return Err(why(&Error::from_hresult(windows::Win32::Foundation::WIN32_ERROR(code).to_hresult())));
        }
        bytes.extend_from_slice(&some[..read as usize]);
        match kind {
            WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE => return Err("the server ended the connection".into()),
            _ if bytes.len() > MOST => return Err("the server says too much".into()),
            WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE => return Ok(String::from_utf8_lossy(&bytes).into_owned()),
            WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE => bytes.clear(),
            _ => {}
        }
    }
}

/// Shows a page in the user's own browser. Nothing but a page: anything else would be started.
pub fn browse(url: &str) {
    if parse(url, "https://").is_some() {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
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

/// 32 bytes that nobody can guess.
pub fn random() -> [u8; 32] {
    let mut bytes = [0; 32];
    let code = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(code.is_ok(), "Windows has no random numbers");
    bytes
}

/// Only for the beginning of a WebSocket, which wants it: it keeps no secret.
pub fn sha1(bytes: &[u8]) -> [u8; 20] {
    let mut hash = [0; 20];
    let code = unsafe { BCryptHash(BCRYPT_SHA1_ALG_HANDLE, None, bytes, &mut hash) };
    assert!(code.is_ok(), "Windows counts no hash");
    hash
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    let code = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) };
    assert!(code.is_ok(), "Windows cannot make a hash");
    hash
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread::{self, JoinHandle};

    use super::*;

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
                let long = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |n| n.parse().unwrap());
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
        assert!(asked.contains("\r\nAuthorization: Bearer xEvil: 1\r\n") && asked.contains("\r\nUser-Agent: Umbercast/") && asked.contains("\r\nContent-Type: application/x-www-form-urlencoded\r\n"), "{asked}");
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
        let key = asked.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap();
        let mut hash = [0; 20];
        let riddle = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        unsafe { BCryptHash(windows::Win32::Security::Cryptography::BCRYPT_SHA1_ALG_HANDLE, None, riddle.as_bytes(), &mut hash) }.unwrap();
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
