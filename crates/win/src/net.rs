//! The web, through Windows: it encrypts, checks that a server is who it says it is, and knows the user's proxy.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

use crate::web::{MOST, Request, Url};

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
fn begin(url: &Url, request: &Request, socket: bool) -> Result<(Handle, Handle, u16)> {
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

/// An answer that has begun to come.
pub struct Reply {
    pub status: u16,
    asked: Handle,
    _there: Handle,
}

pub fn send(url: &Url, request: &Request) -> std::result::Result<Reply, String> {
    let (asked, there, status) = begin(url, request, false).map_err(|e| why(&e))?;
    Ok(Reply { status, asked, _there: there })
}

impl Reply {
    pub fn read(&mut self, most: usize, patience: Duration, got: &mut dyn FnMut(usize)) -> std::result::Result<Vec<u8>, String> {
        read(&self.asked, most, patience, got).map_err(|e| why(&e))
    }

    /// Where it sends whoever asked.
    pub fn elsewhere(&self) -> Option<String> {
        let mut place = vec![0u16; 8192];
        let mut long = size_of_val(&place[..]) as u32;
        unsafe { WinHttpQueryHeaders(self.asked.0, WINHTTP_QUERY_LOCATION, PCWSTR::null(), Some(place.as_mut_ptr().cast()), &mut long, std::ptr::null_mut()) }.ok()?;
        Some(crate::narrow(&place))
    }
}

/// A WebSocket.
pub struct Talk {
    socket: Handle,
    _there: Handle,
}

impl Talk {
    /// Nothing if the server wants none.
    pub fn open(url: &Url) -> std::result::Result<Option<Self>, String> {
        let work = || -> Result<Option<Self>> {
            let (asked, there, status) = begin(url, &Request::get(""), true)?;
            Ok(if status == 101 { Some(Self { socket: Handle::new(unsafe { WinHttpWebSocketCompleteUpgrade(asked.0, None) })?, _there: there }) } else { None })
        };
        work().map_err(|e| why(&e))
    }

    /// Waits for the next text.
    pub fn next(&mut self) -> std::result::Result<String, String> {
        let (mut bytes, mut some) = (Vec::new(), vec![0u8; 16384]);
        loop {
            let (mut read, mut kind) = (0, WINHTTP_WEB_SOCKET_BUFFER_TYPE::default());
            let code = unsafe { WinHttpWebSocketReceive(self.socket.0, some.as_mut_ptr().cast(), some.len() as u32, &mut read, &mut kind) };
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
}

/// Shows a page in the user's own browser.
pub fn show(url: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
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
