//! Who is logged in at the platforms. The user logs in on a platform's own page, in their own browser, and never
//! enters a password here. What the platform gives for it, the tokens, is kept in one file that only this user of
//! this computer can open, and is sent to that platform alone.

mod login;
mod servers;
#[cfg(test)]
pub mod tests;
mod youtube;

use std::collections::HashMap;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use umbercast_core::project::write_whole;
use umbercast_core::rtmp::Address;
use umbercast_win::secret::{self, KEEPER};
use umbercast_win::web::{self, Answer, Request, Socket, query};

use crate::settings::{Destination, Platform};
use crate::stream;
pub use login::KICK_COMES_BACK_TO;
pub use servers::Server;
pub use youtube::chat as youtube_chat;

/// What reaches the platforms. Tests have one of their own, so that none of them does.
pub trait Web: Send + Sync {
    fn ask(&self, request: &Request) -> Result<Answer, String>;
    fn listen(&self, url: &str) -> Result<Box<dyn Ear>, String>;
    /// Shows a page in the user's browser.
    fn browse(&self, page: &str);
    /// Fetches a file of at most so many bytes, and tells how many there are.
    fn fetch(&self, from: &str, most: usize, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String>;
    /// How long it takes to reach a server.
    fn reach(&self, address: &Address) -> Option<Duration>;
}

/// A connection over which a platform says something whenever there is something to say.
pub trait Ear: Send {
    /// The next text, or nothing if none comes in time.
    fn read(&self, patience: Duration) -> Result<Option<String>, String>;
}

impl Ear for Socket {
    fn read(&self, patience: Duration) -> Result<Option<String>, String> {
        self.read(patience)
    }
}

pub struct Internet;

impl Web for Internet {
    fn ask(&self, request: &Request) -> Result<Answer, String> {
        web::ask(request)
    }

    fn listen(&self, url: &str) -> Result<Box<dyn Ear>, String> {
        Ok(Box::new(Socket::open(url)?))
    }

    fn browse(&self, page: &str) {
        web::browse(page);
    }

    fn fetch(&self, from: &str, most: usize, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String> {
        web::fetch(from, most, got)
    }

    fn reach(&self, address: &Address) -> Option<Duration> {
        servers::reach(address)
    }
}

/// What a platform knows this program by. The user gets it there once, for free.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ids {
    pub id: String,
    /// Twitch wants none of a program that everybody can look into.
    pub secret: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Account {
    /// The platform's number for the user, and the name it shows.
    user: String,
    name: String,
    access: String,
    refresh: String,
    /// The platform does not take the tokens any more.
    #[serde(default)]
    lapsed: bool,
}

/// What is in the file.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    ids: HashMap<Platform, Ids>,
    accounts: HashMap<Platform, Account>,
    /// The broadcast made last at YouTube, until it has begun or is taken back.
    broadcast: Option<String>,
}

/// How a login goes that is under way, or why the last one came to nothing.
#[derive(Clone, PartialEq, Debug)]
pub enum Login {
    /// For the user: on this page, which may ask whether it shows the same code.
    Waiting { page: String, code: String },
    Failed(String),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Trouble {
    LoggedOut(Platform),
    /// With the status, and what the platform says about it.
    Refused(u16, String),
    Unreachable(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::LoggedOut(platform) => write!(f, "log in to {} again in the settings, on the page Stream", platform.name()),
            Self::Refused(_, why) | Self::Unreachable(why) => f.write_str(why),
        }
    }
}

/// What is in the file of the logins; nothing if it says nothing to this user of this computer. An error if that may be
/// different later.
fn kept_in(file: &Path) -> std::io::Result<Option<Kept>> {
    // Another program can have it for a moment, as while it is backed up.
    let mut tries = if cfg!(test) { 1 } else { 40 };
    let found = loop {
        match std::fs::read(file) {
            Err(e) if e.kind() != ErrorKind::NotFound && tries > 1 => (tries, _) = (tries - 1, thread::sleep(Duration::from_millis(50))),
            found => break found,
        }
    };
    match found {
        Ok(sealed) => match String::from_utf8(sealed).ok().and_then(|sealed| secret::open(sealed.trim())) {
            None if secret::locked() => Err(std::io::Error::other("your keyring is locked or missing")),
            text => Ok(text.and_then(|text| serde_json::from_str(&text).ok())),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Some(Kept::default())),
        Err(e) => Err(e),
    }
}

pub struct Accounts {
    web: Arc<dyn Web>,
    file: PathBuf,
    kept: Mutex<Kept>,
    /// The file is there and could not be read: it is not written over before it was.
    unread: AtomicBool,
    /// With a number each, so that one that was cancelled finds out.
    logins: Mutex<HashMap<Platform, (u32, Option<Login>)>>,
    /// One at a time gets new tokens: the old ones are good for that only once.
    renewing: Mutex<()>,
    near: Mutex<servers::Near>,
    looked_after: Once,
}

impl Accounts {
    /// The platforms one can log in to.
    pub const PLATFORMS: [Platform; 3] = [Platform::Twitch, Platform::YouTube, Platform::Kick];

    pub fn open(file: PathBuf, web: Arc<dyn Web>, trouble: &mut Vec<String>) -> Arc<Self> {
        let read = kept_in(&file);
        let unread = read.is_err();
        let kept = read.unwrap_or_else(|why| {
            trouble.push(format!("Your logins at the platforms cannot be read now: {why}. They are still there: start Umbercast again."));
            Some(Kept::default())
        });
        let kept = kept.unwrap_or_else(|| {
            trouble.push("Your logins at the platforms were saved by another user or on another computer, or the file is damaged. Log in again: Settings, Stream.".into());
            Kept::default()
        });
        let this = Arc::new(Self { web, file, kept: Mutex::new(kept), unread: unread.into(), logins: Mutex::default(), renewing: Mutex::default(), near: Mutex::default(), looked_after: Once::new() });
        this.look_after();
        this
    }

    /// Asks Twitch every hour whether it still takes the token. It wants that of every program that keeps one.
    fn look_after(self: &Arc<Self>) {
        if self.user(Platform::Twitch).is_none() {
            return;
        }
        self.looked_after.call_once(|| {
            let this = Arc::downgrade(self);
            thread::spawn(move || {
                while let Some(this) = this.upgrade() {
                    _ = this.ask(Platform::Twitch, Request::get("https://id.twitch.tv/oauth2/validate"));
                    drop(this);
                    thread::sleep(Duration::from_secs(3600));
                }
            });
        });
    }

    /// Changes what is kept, and writes it.
    fn change(&self, how: impl FnOnce(&mut Kept)) -> Result<(), String> {
        let mut kept = self.kept.lock().unwrap();
        if self.unread.load(Ordering::Relaxed) {
            secret::ask_again();
            *kept = kept_in(&self.file).map_err(|why| format!("Your login could not be saved: {why}"))?.unwrap_or_default();
            self.unread.store(false, Ordering::Relaxed);
        }
        how(&mut kept);
        let text = serde_json::to_string(&*kept).map_err(|e| e.to_string())?;
        let sealed = secret::seal(&text).ok_or_else(|| format!("{KEEPER} could not encrypt your login, so it is only known until Umbercast is closed."))?;
        // Of a new user there is no folder yet.
        let folder = self.file.parent().map_or(Ok(()), std::fs::create_dir_all);
        folder.and_then(|()| write_whole(&self.file, sealed.as_bytes())).map_err(|e| format!("Your login could not be saved: {e}"))
    }

    fn account(&self, platform: Platform) -> Option<Account> {
        self.kept.lock().unwrap().accounts.get(&platform).cloned()
    }

    /// The name of who is logged in, and whether that has to be done again.
    pub fn name(&self, platform: Platform) -> Option<(String, bool)> {
        self.account(platform).map(|a| (a.name, a.lapsed))
    }

    /// The platform's number for the user, while the platform takes the tokens.
    pub fn user(&self, platform: Platform) -> Option<String> {
        self.account(platform).filter(|a| !a.lapsed).map(|a| a.user)
    }

    /// Those of the user. For Twitch, whoever builds Umbercast can give it an ID that serves all.
    pub fn ids(&self, platform: Platform) -> Ids {
        let own = self.kept.lock().unwrap().ids.get(&platform).cloned().unwrap_or_default();
        match option_env!("UMBERCAST_TWITCH_ID") {
            Some(id) if platform == Platform::Twitch && own.id.is_empty() => Ids { id: id.into(), ..own },
            _ => own,
        }
    }

    pub fn set_ids(&self, platform: Platform, ids: Ids) -> Result<(), String> {
        self.change(|kept| _ = kept.ids.insert(platform, ids))
    }

    pub fn login_of(&self, platform: Platform) -> Option<Login> {
        self.logins.lock().unwrap().get(&platform).and_then(|(_, login)| login.clone())
    }

    /// Shows the platform's page and waits, on a thread of its own, until the user has said yes there.
    pub fn login(self: &Arc<Self>, platform: Platform) {
        let number = {
            let mut logins = self.logins.lock().unwrap();
            let number = logins.get(&platform).map_or(0, |(number, _)| *number) + 1;
            logins.insert(platform, (number, Some(Login::Waiting { page: String::new(), code: String::new() })));
            number
        };
        let this = self.clone();
        thread::spawn(move || {
            let given = login::Attempt { accounts: &this, platform, number }.run();
            let mut logins = this.logins.lock().unwrap();
            if logins.get(&platform).is_none_or(|(now, _)| *now != number) {
                return;
            }
            let kept = given.map_err(|e| e.to_string()).and_then(|account| this.change(|kept| _ = kept.accounts.insert(platform, account)));
            logins.insert(platform, (number, kept.err().map(Login::Failed)));
            drop(logins);
            this.look_after();
        });
    }

    /// Ends a login that is under way, or forgets why the last one failed.
    pub fn cancel(&self, platform: Platform) {
        self.logins.lock().unwrap().get_mut(&platform).into_iter().for_each(|(number, login)| (*number, *login) = (*number + 1, None));
    }

    /// Shows the page of the login under way once more.
    pub fn show_again(&self, platform: Platform) {
        if let Some(Login::Waiting { page, .. }) = self.login_of(platform) {
            self.web.browse(&page);
        }
    }

    pub fn listen(&self, url: &str) -> Result<Box<dyn Ear>, String> {
        self.web.listen(url)
    }

    pub fn browse(&self, page: &str) {
        self.web.browse(page);
    }

    pub fn web(&self) -> Arc<dyn Web> {
        self.web.clone()
    }

    /// Forgets the tokens, and has the platform forget them too.
    pub fn logout(&self, platform: Platform) -> Result<(), String> {
        let (account, ids) = (self.account(platform), self.ids(platform));
        let forgotten = self.change(|kept| _ = kept.accounts.remove(&platform));
        if let Some(Account { access, refresh, .. }) = account {
            let request = match platform {
                Platform::Twitch => Request::post("https://id.twitch.tv/oauth2/revoke").form(&[("client_id", &ids.id), ("token", &access)]),
                Platform::YouTube => Request::post("https://oauth2.googleapis.com/revoke").form(&[("token", &refresh)]),
                _ => Request::post(format!("https://id.kick.com/oauth/revoke?{}", query(&[("token", &refresh), ("token_hint_type", "refresh_token")]))),
            };
            let web = self.web.clone();
            thread::spawn(move || _ = web.ask(&request));
        }
        forgotten
    }

    /// Asks a platform for something in the name of who is logged in there.
    pub fn ask(&self, platform: Platform, request: Request) -> Result<Value, Trouble> {
        let mut account = self.account(platform).filter(|a| !a.lapsed).ok_or(Trouble::LoggedOut(platform))?;
        let mut renewed = false;
        loop {
            let mut request = request.clone().with("Authorization", format!("Bearer {}", account.access));
            if platform == Platform::Twitch {
                request = request.with("Client-Id", self.ids(platform).id);
            }
            let answer = self.web.ask(&request).map_err(Trouble::Unreachable)?;
            if answer.status != 401 || renewed {
                return read(&answer);
            }
            (account, renewed) = (self.renew(platform, &account.access)?, true);
        }
    }

    /// Gets new tokens instead of those with `access`, which the platform does not take any more.
    fn renew(&self, platform: Platform, access: &str) -> Result<Account, Trouble> {
        let _one = self.renewing.lock().unwrap();
        let mut account = self.account(platform).filter(|a| !a.lapsed).ok_or(Trouble::LoggedOut(platform))?;
        if account.access != access {
            // Another thread was quicker.
            return Ok(account);
        }
        let ids = self.ids(platform);
        let mut pairs = vec![("grant_type", "refresh_token"), ("refresh_token", account.refresh.as_str()), ("client_id", &ids.id)];
        if !ids.secret.is_empty() {
            pairs.push(("client_secret", &ids.secret));
        }
        let answer = self.web.ask(&Request::post(token_address(platform)).form(&pairs)).map_err(Trouble::Unreachable)?;
        let given = tokens(&answer);
        match &given {
            Ok((access, refresh)) => {
                account.access.clone_from(access);
                // Google's stays the same.
                refresh.iter().for_each(|r| account.refresh.clone_from(r));
            }
            Err(Trouble::Refused(400 | 401, _)) => account.lapsed = true,
            Err(e) => return Err(e.clone()),
        }
        // Not saved, it is still good until Umbercast is closed. Logged out meanwhile, it stays so.
        _ = self.change(|kept| if let Some(old) = kept.accounts.get_mut(&platform).filter(|old| old.access == access) { *old = account.clone() });
        given.map(|_| account).map_err(|_| Trouble::LoggedOut(platform))
    }

    /// The page with nothing but the user's chat at Kick.
    pub fn kick_chat(&self) -> Option<String> {
        let (name, _) = self.name(Platform::Kick)?;
        let plain = !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c));
        plain.then(|| format!("https://kick.com/popout/{name}/chat"))
    }

    /// Where a stream to `destination` goes, if the platform has to be asked for it.
    pub fn door(self: &Arc<Self>, destination: &Destination) -> Option<Arc<dyn stream::Door>> {
        let nearest = destination.platform == Platform::Twitch && destination.own().is_none();
        (destination.account || nearest).then(|| Arc::new(Door { accounts: self.clone(), destination: destination.clone(), made: Mutex::default() }) as _)
    }
}

/// The way to one platform.
struct Door {
    accounts: Arc<Accounts>,
    destination: Destination,
    /// The broadcast that was made for it at YouTube.
    made: Mutex<Option<String>>,
}

impl stream::Door for Door {
    fn open(&self) -> Result<(Address, String), String> {
        let (accounts, to) = (&self.accounts, &self.destination);
        let (server, key) = if to.account {
            let given = match to.platform {
                Platform::Twitch => accounts.twitch_key().map(|key| (None, key)),
                Platform::Kick => accounts.kick_way(),
                _ => youtube::begin(accounts, &to.title, to.privacy).map(|way| {
                    if way.made.is_some() {
                        *self.made.lock().unwrap() = way.made;
                    }
                    (Some(way.server), way.key)
                }),
            };
            given.map_err(|e| e.to_string())?
        } else {
            (None, secret::open(&to.sealed).ok_or("the stream key cannot be read. Enter it again.")?)
        };
        let address = to.own().or_else(|| match server {
            // It was not the user who wrote it: an unencrypted one is a mistake.
            Some(server) => Address::parse(&server).filter(|a| a.encrypted),
            None if to.platform == Platform::Twitch => accounts.nearest().or_else(|| to.address()),
            None => to.address(),
        });
        Ok((address.ok_or("the platform named a server that is not encrypted")?, key))
    }

    fn close(&self) {
        if let Some(made) = self.made.lock().unwrap().take() {
            // What is left is taken back at the next start.
            _ = youtube::take_back(&self.accounts, &made);
        }
    }
}

impl Accounts {
    fn twitch_key(&self) -> Result<String, Trouble> {
        let user = self.user(Platform::Twitch).ok_or(Trouble::LoggedOut(Platform::Twitch))?;
        let given = self.ask(Platform::Twitch, Request::get(format!("https://api.twitch.tv/helix/streams/key?{}", query(&[("broadcaster_id", &user)]))))?;
        text(&given["data"][0]["stream_key"])
    }

    fn kick_way(&self) -> Result<(Option<String>, String), Trouble> {
        let given = self.ask(Platform::Kick, Request::get("https://api.kick.com/public/v1/channels"))?;
        let stream = &given["data"][0]["stream"];
        let (server, key) = (text(&stream["url"])?, text(&stream["key"])?);
        let server = server.trim_end_matches('/');
        // Kick leaves out what its servers call the application.
        let whole = server.split_once("://").is_some_and(|(_, rest)| rest.contains('/'));
        Ok((Some(if whole { server.to_owned() } else { format!("{server}/app") }), key))
    }
}

fn token_address(platform: Platform) -> &'static str {
    match platform {
        Platform::Twitch => "https://id.twitch.tv/oauth2/token",
        Platform::YouTube => "https://oauth2.googleapis.com/token",
        _ => "https://id.kick.com/oauth/token",
    }
}

/// The token to ask with, and the one to get new ones with if there is a new one.
fn tokens(answer: &Answer) -> Result<(String, Option<String>), Trouble> {
    let given = read(answer)?;
    Ok((text(&given["access_token"])?, text(&given["refresh_token"]).ok()))
}

fn strange() -> Trouble {
    Trouble::Unreachable("the platform gave an answer that Umbercast does not understand".into())
}

/// A text that has to be there.
fn text(value: &Value) -> Result<String, Trouble> {
    value.as_str().filter(|t| !t.is_empty()).map(str::to_owned).ok_or_else(strange)
}

/// What a platform gave, or what it says is wrong.
fn read(answer: &Answer) -> Result<Value, Trouble> {
    let given: Value = serde_json::from_str(&answer.text).unwrap_or_default();
    if (200..300).contains(&answer.status) {
        return Ok(given);
    }
    // First as Twitch and Kick say it, then as Google does, and last as all do about tokens.
    let said = [&given["message"], &given["error"]["message"], &given["error_description"], &given["error"]];
    let why = said.into_iter().find_map(Value::as_str).map(|why| clean(why, 200)).filter(|why| !why.is_empty());
    Err(Trouble::Refused(answer.status, why.unwrap_or_else(|| format!("the platform refused it ({})", answer.status))))
}

/// A text of somebody else's, fit to be shown: one line of at most so many letters, without those that nobody can
/// see or that turn the letters around them.
pub fn clean(text: &str, most: usize) -> String {
    let unseen = |c: char| matches!(c as u32, 0x200B..=0x200C | 0x200E..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF | 0x061C | 0xE0000..=0xE007F);
    let mut out = String::new();
    let mut letters = 0;
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        let word: String = word.chars().filter(|c| !unseen(*c)).collect();
        if word.is_empty() {
            continue;
        }
        if letters > 0 {
            out.push(' ');
            letters += 1;
        }
        for c in word.chars() {
            if letters + 1 >= most {
                out.push('…');
                return out;
            }
            out.push(c);
            letters += 1;
        }
    }
    out
}
