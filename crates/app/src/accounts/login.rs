//! Logging in. At Twitch the user confirms a code on its page: <https://dev.twitch.tv/docs/authentication/>. YouTube
//! and Kick send the browser back to this computer with a code that is worth nothing without what only this login
//! knows: <https://www.rfc-editor.org/rfc/rfc8252>.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use umbercast_win::web::{Request, query, random, sha256};

use super::{Account, Accounts, Login, Trouble, clean, read, strange, text, token_address, tokens};
use crate::settings::Platform;

/// How long the user may take on the page.
const PATIENCE: Duration = Duration::from_secs(600);
/// Kick has to be told beforehand where it sends the browser to, to the letter.
const KICK_PORT: u16 = 47813;
pub const KICK_COMES_BACK_TO: &str = "http://localhost:47813/kick";

/// What Umbercast may do at Twitch: read the stream key, read and write the chat, and see who follows, subscribes and
/// cheers.
const TWITCH: &str = "channel:read:stream_key user:read:chat user:write:chat moderator:read:followers channel:read:subscriptions bits:read";

/// A login that is under way.
pub(super) struct Attempt<'a> {
    pub accounts: &'a Accounts,
    pub platform: Platform,
    pub number: u32,
}

impl Attempt<'_> {
    pub fn run(&self) -> Result<Account, Trouble> {
        match self.platform {
            Platform::Twitch => self.twitch(),
            Platform::YouTube => {
                let more = "&access_type=offline&prompt=consent";
                let (access, refresh) = self.by_browser(0, "https://accounts.google.com/o/oauth2/v2/auth", "https://www.googleapis.com/auth/youtube", more)?;
                let given = self.first(&access, Request::get("https://youtube.googleapis.com/youtube/v3/channels?part=snippet&mine=true"))?;
                let channel = &given["items"][0];
                let user = text(&channel["id"]).map_err(|_| Trouble::Unreachable("this Google account has no channel at YouTube yet".into()))?;
                Ok(self.account(user, &channel["snippet"]["title"], access, refresh))
            }
            _ => {
                let (access, refresh) = self.by_browser(KICK_PORT, "https://id.kick.com/oauth/authorize", "user:read channel:read streamkey:read chat:write", "")?;
                let given = self.first(&access, Request::get("https://api.kick.com/public/v1/channels"))?;
                let channel = &given["data"][0];
                let user = channel["broadcaster_user_id"].as_u64().ok_or_else(strange)?.to_string();
                Ok(self.account(user, &channel["slug"], access, refresh))
            }
        }
    }

    fn account(&self, user: String, name: &Value, access: String, refresh: Option<String>) -> Account {
        let name = clean(name.as_str().unwrap_or(self.platform.name()), 60);
        Account { user, name, access, refresh: refresh.unwrap_or_default(), lapsed: false }
    }

    /// Asks with a token that is not kept yet.
    fn first(&self, access: &str, request: Request) -> Result<Value, Trouble> {
        read(&self.accounts.web.ask(&request.with("Authorization", format!("Bearer {access}"))).map_err(Trouble::Unreachable)?)
    }

    fn wanted(&self) -> bool {
        self.accounts.logins.lock().unwrap().get(&self.platform).is_some_and(|(number, _)| *number == self.number)
    }

    fn show(&self, page: String, code: String) {
        self.accounts.web.browse(&page);
        if let Some((_, login)) = self.accounts.logins.lock().unwrap().get_mut(&self.platform).filter(|(number, _)| *number == self.number) {
            *login = Some(Login::Waiting { page, code });
        }
    }

    fn twitch(&self) -> Result<Account, Trouble> {
        let (web, id) = (&self.accounts.web, self.accounts.ids(self.platform).id);
        let asked = Request::post("https://id.twitch.tv/oauth2/device").form(&[("client_id", &id), ("scopes", TWITCH)]);
        let given = read(&web.ask(&asked).map_err(Trouble::Unreachable)?)?;
        let page = text(&given["verification_uri"])?;
        // Only its own: this opens in the user's browser.
        if !page.starts_with("https://www.twitch.tv/") {
            return Err(strange());
        }
        self.show(page, clean(&text(&given["user_code"])?, 20));
        let device = text(&given["device_code"])?;
        let pause = Duration::from_secs(given["interval"].as_u64().unwrap_or(5).clamp(1, 30));
        let until = Instant::now() + PATIENCE;
        let poll = [("client_id", id.as_str()), ("scopes", TWITCH), ("device_code", &device), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")];
        let poll = Request::post(token_address(self.platform)).form(&poll);
        loop {
            self.rest(pause, until)?;
            let (access, refresh) = match web.ask(&poll).map(|answer| tokens(&answer)) {
                // Not said yes yet, or offline for a moment.
                Ok(Err(Trouble::Refused(400, why))) if why == "authorization_pending" => continue,
                Err(_) => continue,
                Ok(Err(Trouble::Refused(400, _))) => return Err(denied()),
                Ok(given) => given?,
            };
            let who = self.first(&access, Request::get("https://id.twitch.tv/oauth2/validate"))?;
            return Ok(self.account(text(&who["user_id"])?, &who["login"], access, refresh));
        }
    }

    /// Waits, unless it is not wanted any more or took too long.
    fn rest(&self, long: Duration, until: Instant) -> Result<(), Trouble> {
        let end = Instant::now() + long;
        loop {
            if !self.wanted() {
                return Err(Trouble::Unreachable("cancelled".into()));
            }
            if Instant::now() > until {
                return Err(Trouble::Unreachable("it took too long. Try again.".into()));
            }
            if Instant::now() >= end {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Has the user log in on `page`, and gets the tokens for the code that the browser brings back.
    fn by_browser(&self, port: u16, page: &str, scopes: &str, more: &str) -> Result<(String, Option<String>), Trouble> {
        let ids = self.accounts.ids(self.platform);
        // Only this computer can reach it, and only for as long as this login takes.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).and_then(|l| l.set_nonblocking(true).map(|()| l));
        let listener = listener.map_err(|e| Trouble::Unreachable(format!("another program is where the browser has to come back to, port {port}: {e}")))?;
        let back = if port > 0 { KICK_COMES_BACK_TO.to_owned() } else { format!("http://127.0.0.1:{}", listener.local_addr().map_err(|e| Trouble::Unreachable(e.to_string()))?.port()) };
        let (state, verifier) = (letters(&random()), letters(&random()));
        let asked = query(&[
            ("response_type", "code"),
            ("client_id", &ids.id),
            ("redirect_uri", &back),
            ("scope", scopes),
            ("state", &state),
            ("code_challenge", &letters(&sha256(verifier.as_bytes()))),
            ("code_challenge_method", "S256"),
        ]);
        self.show(format!("{page}?{asked}{more}"), String::new());
        let until = Instant::now() + PATIENCE;
        let code = loop {
            self.rest(Duration::from_millis(50), until)?;
            if let Ok((mut browser, _)) = listener.accept()
                && let Some(answer) = heard(&mut browser, &state)
            {
                break answer?;
            }
        };
        drop(listener);
        let mut pairs = vec![("grant_type", "authorization_code"), ("code", code.as_str()), ("code_verifier", &verifier), ("redirect_uri", &back), ("client_id", &ids.id)];
        if !ids.secret.is_empty() {
            pairs.push(("client_secret", &ids.secret));
        }
        tokens(&self.accounts.web.ask(&Request::post(token_address(self.platform)).form(&pairs)).map_err(Trouble::Unreachable)?)
    }
}

fn denied() -> Trouble {
    Trouble::Unreachable("you did not allow it on the platform's page".into())
}

/// Bytes as 64 letters that may be in an address.
fn letters(bytes: &[u8]) -> String {
    let all: Vec<char> = ('A'..='Z').chain('a'..='z').chain('0'..='9').chain(['-', '_']).collect();
    let bit = |n: usize| bytes[n / 8] >> (7 - n % 8) & 1;
    let bits: Vec<u8> = (0..bytes.len() * 8).map(bit).collect();
    // The last one is filled up with zeros.
    bits.chunks(6).map(|six| all[(six.iter().fold(0, |n, b| n << 1 | usize::from(*b))) << (6 - six.len())]).collect()
}

/// What a browser that comes back brings along: a code, or why there is none. Nothing if it is about something else,
/// or if it is not the one that was sent: only that one knows `state`.
fn heard(browser: &mut TcpStream, state: &str) -> Option<Result<String, Trouble>> {
    let asked = first_line(browser)?;
    let query = asked.strip_prefix("GET ")?.split(' ').next()?.split_once('?').map_or("", |(_, query)| query);
    let get = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')).map(unescape);
    if get("state").as_deref() != Some(state) {
        _ = browser.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return None;
    }
    let code = get("code").filter(|code| !code.is_empty());
    let said = if code.is_some() { "Done. You can close this page and go back to Umbercast." } else { "You are not logged in. You can close this page." };
    let page = format!("<!doctype html><meta charset=utf-8><title>Umbercast</title><body style=\"font:18px 'Segoe UI';background:#1d1f26;color:#fff;margin:20vh auto;text-align:center\"><p>{said}");
    _ = write!(browser, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}", page.len());
    Some(code.ok_or_else(|| match get("error").as_deref() {
        None | Some("access_denied") => denied(),
        Some(why) => Trouble::Refused(400, clean(why, 200)),
    }))
}

/// The first line of what a browser asks for. One that takes longer than two seconds is none.
fn first_line(browser: &mut TcpStream) -> Option<String> {
    browser.set_nonblocking(false).ok()?;
    browser.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    let until = Instant::now() + Duration::from_secs(2);
    let (mut all, mut some) = (Vec::new(), [0; 2048]);
    // All of it: Windows cuts off the answer to a question that was not read to its end.
    while !all.windows(4).any(|end| end == b"\r\n\r\n") {
        let n = browser.read(&mut some).ok()?;
        if n == 0 || all.len() > 32 * 1024 || Instant::now() > until {
            return None;
        }
        all.extend_from_slice(&some[..n]);
    }
    String::from_utf8_lossy(&all).lines().next().map(str::to_owned)
}

/// A value of an address as it was before it was put there.
fn unescape(text: &str) -> String {
    let (mut out, mut rest) = (Vec::new(), text.as_bytes());
    while let [first, after @ ..] = rest {
        let hex = after.get(..2).and_then(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok());
        (rest, out) = match (first, hex) {
            (b'%', Some(byte)) => (&after[2..], [out, vec![byte]].concat()),
            (b'+', _) => (after, [out, vec![b' ']].concat()),
            _ => (after, [out, vec![*first]].concat()),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_escapes_are_as_others_make_them() {
        // <https://www.rfc-editor.org/rfc/rfc7636#appendix-B>
        assert_eq!(letters(&sha256(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(unescape("a%20b+c%2Fd%C3%B1%zz%4"), "a b c/dñ%zz%4");
    }

    #[test]
    fn one_that_says_nothing_does_not_hold_up_a_login() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let _silent = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let since = Instant::now();
        assert!(heard(&mut listener.accept().unwrap().0, "state").is_none() && since.elapsed() < Duration::from_secs(1));
    }
}
