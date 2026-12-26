//! Platforms that are not there: nothing in the tests reaches a real one.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Instant;

use serde_json::json;

use super::*;
use crate::settings::Privacy;

/// What questions begin like, and what is said to them.
type Answers = (String, VecDeque<(u16, Value)>);

/// Says what a test has told it to say.
#[derive(Default)]
pub struct Pretend {
    pub asked: Mutex<Vec<Request>>,
    /// What was shown in the browser.
    pub pages: Mutex<Vec<String>>,
    /// What every file has in it.
    pub file: Mutex<Vec<u8>>,
    /// The last one of each stays.
    answers: Mutex<Vec<Answers>>,
    near: Mutex<HashMap<String, Duration>>,
    lines: Mutex<Vec<(String, Receiver<String>)>>,
}

struct Line(Receiver<String>);

impl Ear for Line {
    fn read(&self, patience: Duration) -> Result<Option<String>, String> {
        match self.0.recv_timeout(patience) {
            Ok(text) => Ok(Some(text)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("the connection ended".into()),
        }
    }
}

impl Web for Pretend {
    fn ask(&self, request: &Request) -> Result<Answer, String> {
        self.asked.lock().unwrap().push(request.clone());
        let whole = format!("{} {}", request.method, request.url);
        let mut answers = self.answers.lock().unwrap();
        let (_, all) = answers.iter_mut().filter(|(to, _)| whole.starts_with(to.as_str())).max_by_key(|(to, _)| to.len()).ok_or("nobody is there")?;
        let (status, what) = if all.len() > 1 { all.pop_front() } else { all.front().cloned() }.unwrap();
        Ok(Answer { status, text: what.to_string() })
    }

    fn listen(&self, url: &str) -> Result<Box<dyn Ear>, String> {
        let mut lines = self.lines.lock().unwrap();
        let at = lines.iter().position(|(to, _)| to == url).ok_or("nobody is there")?;
        Ok(Box::new(Line(lines.remove(at).1)))
    }

    fn browse(&self, page: &str) {
        self.pages.lock().unwrap().push(page.into());
    }

    fn fetch(&self, _: &str, most: usize, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String> {
        let file = self.file.lock().unwrap().clone();
        got(file.len().min(most));
        Ok(file)
    }

    fn reach(&self, address: &Address) -> Option<Duration> {
        self.near.lock().unwrap().get(&address.host).copied()
    }
}

impl Pretend {
    pub fn answer(&self, to: &str, status: u16, what: Value) {
        let mut answers = self.answers.lock().unwrap();
        match answers.iter_mut().find(|(there, _)| there == to) {
            Some((_, all)) => all.push_back((status, what)),
            None => answers.push((to.into(), [(status, what)].into())),
        }
    }

    /// Forgets what it said to such questions.
    pub fn forget(&self, to: &str) {
        self.answers.lock().unwrap().retain(|(there, _)| there != to);
    }

    pub fn reached(&self, host: &str, time: Duration) {
        self.near.lock().unwrap().insert(host.into(), time);
    }

    /// Something to say things with to who listens there.
    pub fn line(&self, url: &str) -> Sender<String> {
        let (tell, told) = channel();
        self.lines.lock().unwrap().push((url.into(), told));
        tell
    }

    /// What it was asked that begins like this: the whole of it, with what was sent.
    pub fn heard(&self, to: &str) -> Vec<String> {
        let whole = |r: &Request| format!("{} {} {} {:?}", r.method, r.url, r.body.as_ref().map_or("", |(_, text)| text), r.headers);
        self.asked.lock().unwrap().iter().map(whole).filter(|r| r.starts_with(to)).collect()
    }

    /// Puts one in that is logged in.
    pub fn log_in(accounts: &Accounts, platform: Platform, user: &str, name: &str) {
        let account = Account { user: user.into(), name: name.into(), access: "access-1".into(), refresh: "refresh-1".into(), lapsed: false };
        accounts.change(|kept| {
            kept.ids.insert(platform, Ids { id: "id".into(), secret: "secret".into() });
            kept.accounts.insert(platform, account);
        }).unwrap();
    }
}

#[test]
fn logins_that_cannot_be_read_for_a_moment_are_not_lost() {
    let (web, file) = (Arc::new(Pretend::default()), file("held"));
    Pretend::log_in(&Accounts::open(file.clone(), web.clone(), &mut Vec::new()), Platform::Kick, "7", "Ann");
    // As while it is backed up.
    let held = crate::settings::tests::hold(&file);
    let mut trouble = Vec::new();
    let accounts = Accounts::open(file.clone(), web.clone(), &mut trouble);
    assert!(trouble.len() == 1 && trouble[0].contains("still there") && accounts.name(Platform::Kick).is_none(), "{trouble:?}");
    assert!(accounts.change(|kept| kept.accounts.clear()).is_err());
    drop(held);
    // The next change begins with what is in the file.
    Pretend::log_in(&accounts, Platform::Twitch, "8", "Bob");
    let again = Accounts::open(file.clone(), web, &mut Vec::new());
    assert_eq!([Platform::Kick, Platform::Twitch].map(|p| again.name(p).unwrap().0), ["Ann", "Bob"]);
    std::fs::remove_file(file).unwrap();
}

/// This test starts itself where there is no keyring, as there is none while it is locked. Only on Linux can that be had.
#[cfg(target_os = "linux")]
#[test]
fn logins_are_not_lost_while_the_keyring_is_locked() {
    const CHILD: &str = "UMBERCAST_TEST_LOCKED";
    let web = Arc::new(Pretend::default());
    if let Some(file) = std::env::var_os(CHILD).map(PathBuf::from) {
        let (before, mut trouble) = (std::fs::read(&file).unwrap(), Vec::new());
        let accounts = Accounts::open(file.clone(), web, &mut trouble);
        assert!(trouble.len() == 1 && trouble[0].contains("still there"), "{trouble:?}");
        assert!(accounts.change(|kept| kept.accounts.clear()).unwrap_err().contains("keyring"));
        assert_eq!(std::fs::read(&file).unwrap(), before);
        return;
    }
    let file = file("locked");
    Pretend::log_in(&Accounts::open(file.clone(), web, &mut Vec::new()), Platform::Kick, "7", "Ann");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "accounts::tests::logins_are_not_lost_while_the_keyring_is_locked"]);
    let ended = child.env(CHILD, &file).env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nowhere").output().unwrap();
    assert!(ended.status.success(), "{}", String::from_utf8_lossy(&ended.stdout));
    std::fs::remove_file(file).unwrap();
}

fn file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("umbercast-accounts-{name}-{}.dat", std::process::id()))
}

fn open(name: &str, web: &Arc<Pretend>) -> Arc<Accounts> {
    let mut trouble = Vec::new();
    let accounts = Accounts::open(file(name), web.clone(), &mut trouble);
    assert_eq!(trouble, Vec::<String>::new());
    accounts
}

pub fn until(what: &str, done: impl Fn() -> bool) {
    let since = Instant::now();
    while !done() {
        assert!(since.elapsed() < Duration::from_secs(10), "never: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

const VALIDATE: &str = "GET https://id.twitch.tv/oauth2/validate";
const TOKEN: &str = "POST https://id.twitch.tv/oauth2/token";

#[test]
fn a_login_at_twitch_is_confirmed_on_its_page() {
    let web = Arc::new(Pretend::default());
    let accounts = open("twitch", &web);
    accounts.set_ids(Platform::Twitch, Ids { id: "my-id".into(), secret: String::new() }).unwrap();
    web.answer("POST https://id.twitch.tv/oauth2/device", 200, json!({ "device_code": "dev", "user_code": "ABCDEFGH", "verification_uri": "https://www.twitch.tv/activate?device-code=ABCDEFGH", "interval": 1 }));
    web.answer(TOKEN, 400, json!({ "status": 400, "message": "authorization_pending" }));
    web.answer(TOKEN, 200, json!({ "access_token": "token_secret", "refresh_token": "refresh_secret" }));
    web.answer(VALIDATE, 200, json!({ "login": "streamer", "user_id": "42" }));
    accounts.login(Platform::Twitch);
    until("the code is there", || matches!(accounts.login_of(Platform::Twitch), Some(Login::Waiting { code, .. }) if code == "ABCDEFGH"));
    assert_eq!(*web.pages.lock().unwrap(), ["https://www.twitch.tv/activate?device-code=ABCDEFGH"]);
    until("logged in", || accounts.name(Platform::Twitch) == Some(("streamer".into(), false)));
    until("nothing is left of it", || accounts.login_of(Platform::Twitch).is_none());
    // In the file nobody else can read it.
    let kept = std::fs::read_to_string(file("twitch")).unwrap();
    assert!(!kept.contains("secret") && !kept.contains("streamer"), "{kept}");
    let again = open("twitch", &web);
    assert_eq!(again.user(Platform::Twitch).as_deref(), Some("42"));
    // Logged out, Twitch forgets it too.
    web.answer("POST https://id.twitch.tv/oauth2/revoke", 200, json!(null));
    again.logout(Platform::Twitch).unwrap();
    until("revoked", || web.heard("POST https://id.twitch.tv/oauth2/revoke").iter().any(|r| r.contains("token=token_secret")));
    assert_eq!(open("twitch", &web).name(Platform::Twitch), None);
    std::fs::remove_file(file("twitch")).unwrap();
}

#[test]
fn a_login_can_be_refused_and_cancelled() {
    let web = Arc::new(Pretend::default());
    let accounts = open("refused", &web);
    web.answer("POST https://id.twitch.tv/oauth2/device", 400, json!({ "status": 400, "message": "invalid client" }));
    accounts.login(Platform::Twitch);
    until("it failed", || accounts.login_of(Platform::Twitch) == Some(Login::Failed("invalid client".into())));
    // A page that is not Twitch's is not shown.
    web.forget("POST https://id.twitch.tv/oauth2/device");
    web.answer("POST https://id.twitch.tv/oauth2/device", 200, json!({ "device_code": "dev", "user_code": "A", "verification_uri": "https://www.twitch.tv.evil.example/" }));
    accounts.login(Platform::Twitch);
    until("it failed", || matches!(accounts.login_of(Platform::Twitch), Some(Login::Failed(why)) if why.contains("does not understand")));
    assert!(web.pages.lock().unwrap().is_empty());
    accounts.login(Platform::YouTube);
    until("the page is there", || !web.pages.lock().unwrap().is_empty());
    accounts.cancel(Platform::YouTube);
    assert_eq!(accounts.login_of(Platform::YouTube), None);
    thread::sleep(Duration::from_millis(200));
    assert_eq!((accounts.login_of(Platform::YouTube), accounts.name(Platform::YouTube)), (None, None));
}

/// What a browser gets that comes back with `query`.
fn come_back(to: &str, query: &str) -> String {
    let (host, path) = to.strip_prefix("http://").unwrap().split_once('/').unwrap_or((to.strip_prefix("http://").unwrap(), ""));
    let mut browser = TcpStream::connect(host).unwrap();
    write!(browser, "GET /{path}?{query} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut said = String::new();
    browser.read_to_string(&mut said).unwrap();
    said
}

#[test]
fn a_login_at_youtube_comes_back_from_the_browser() {
    let web = Arc::new(Pretend::default());
    let accounts = open("youtube", &web);
    accounts.set_ids(Platform::YouTube, Ids { id: "my id".into(), secret: "own".into() }).unwrap();
    web.answer("POST https://oauth2.googleapis.com/token", 200, json!({ "access_token": "a", "refresh_token": "r" }));
    web.answer("GET https://youtube.googleapis.com/youtube/v3/channels", 200, json!({ "items": [{ "id": "UC1", "snippet": { "title": "My \u{202E}Channel\n" } }] }));
    accounts.login(Platform::YouTube);
    until("the page is there", || !web.pages.lock().unwrap().is_empty());
    let page = web.pages.lock().unwrap()[0].clone();
    let get = |name: &str| page.split(['?', '&']).find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')).unwrap().replace("%3A", ":").replace("%2F", "/");
    assert!(page.starts_with("https://accounts.google.com/o/oauth2/v2/auth?") && get("client_id") == "my%20id" && get("access_type") == "offline");
    let back = get("redirect_uri");
    assert!(back.starts_with("http://127.0.0.1:"), "{back}");
    // Another page on this computer cannot bring a code of its own.
    assert!(come_back(&back, "state=guessed&code=evil").starts_with("HTTP/1.1 404"));
    let said = come_back(&back, &format!("state={}&code=4%2Fgood", get("state")));
    assert!(said.starts_with("HTTP/1.1 200") && said.contains("Done."), "{said}");
    until("logged in", || accounts.name(Platform::YouTube) == Some(("My Channel".into(), false)));
    let asked = web.heard("POST https://oauth2.googleapis.com/token").remove(0);
    assert!(asked.contains("code=4%2Fgood") && asked.contains("client_secret=own"));
    // Only who began it knows this.
    let verifier = asked.split("code_verifier=").nth(1).unwrap().split('&').next().unwrap();
    assert!(verifier.len() == 43 && !page.contains(verifier));
    std::fs::remove_file(file("youtube")).unwrap();
}

#[test]
fn a_token_that_has_lapsed_is_renewed_once() {
    let web = Arc::new(Pretend::default());
    let accounts = open("renew", &web);
    Pretend::log_in(&accounts, Platform::Twitch, "42", "streamer");
    let what = "GET https://api.twitch.tv/helix/streams/key";
    web.answer(what, 401, json!({ "message": "Invalid OAuth token" }));
    web.answer(what, 200, json!({ "data": [{ "stream_key": "live_1" }] }));
    web.answer(TOKEN, 200, json!({ "access_token": "access-2", "refresh_token": "refresh-2" }));
    assert_eq!(accounts.twitch_key(), Ok("live_1".into()));
    let asked = web.heard(what);
    assert!(asked[0].contains("Bearer access-1") && asked[1].contains("Bearer access-2") && asked[1].contains("(\"Client-Id\", \"id\")"), "{asked:?}");
    // It is kept: the old one is good for nothing any more.
    assert!(open("renew", &web).account(Platform::Twitch).unwrap().refresh == "refresh-2");
    // The user took the permission back.
    web.forget(what);
    web.forget(TOKEN);
    web.answer(what, 401, json!({}));
    web.answer(TOKEN, 400, json!({ "message": "Invalid refresh token" }));
    assert_eq!(accounts.twitch_key(), Err(Trouble::LoggedOut(Platform::Twitch)));
    assert_eq!((accounts.name(Platform::Twitch), accounts.user(Platform::Twitch)), (Some(("streamer".into(), true)), None));
    let times = web.asked.lock().unwrap().len();
    assert!(accounts.twitch_key().is_err() && web.asked.lock().unwrap().len() == times, "it is not asked again and again");
    std::fs::remove_file(file("renew")).unwrap();
}

#[test]
fn a_file_of_somebody_else_is_said_and_not_a_crash() {
    std::fs::write(file("else"), "not sealed here").unwrap();
    let mut trouble = Vec::new();
    let accounts = Accounts::open(file("else"), Arc::new(Pretend::default()), &mut trouble);
    assert!(trouble.len() == 1 && accounts.name(Platform::Twitch).is_none());
    std::fs::remove_file(file("else")).unwrap();
}

fn to(platform: Platform) -> Destination {
    Destination { id: 1, platform, account: true, title: "A <new> show".into(), privacy: Privacy::Unlisted, ..Destination::default() }
}

#[test]
fn twitch_gets_the_stream_at_the_nearest_server() {
    let web = Arc::new(Pretend::default());
    let accounts = open("near", &web);
    Pretend::log_in(&accounts, Platform::Twitch, "42", "streamer");
    web.answer("GET https://api.twitch.tv/helix/streams/key?broadcaster_id=42", 200, json!({ "data": [{ "stream_key": "live_1" }] }));
    let ingest = |name: &str, host: &str| json!({ "name": name, "url_template_secure": format!("rtmps://{host}/app/{{stream_key}}") });
    web.answer("GET https://ingest.twitch.tv/ingests", 200, json!({ "ingests": [ingest("Default", "ingest.global-contribute.live-video.net"), ingest("Far", "far.contribute.live-video.net"), ingest("Near", "near.contribute.live-video.net"), ingest("Gone", "gone.contribute.live-video.net"), ingest("Evil", "rented.global-contribute.live-video.net")] }));
    for (host, time) in [("ingest.global-contribute.live-video.net", 22), ("far.contribute.live-video.net", 90), ("near.contribute.live-video.net", 12), ("rented.global-contribute.live-video.net", 1)] {
        web.near.lock().unwrap().insert(host.into(), Duration::from_millis(time));
    }
    let (address, key) = accounts.door(&to(Platform::Twitch)).unwrap().open().unwrap();
    assert_eq!((address.host.as_str(), address.encrypted, address.app.as_str(), key.as_str()), ("near.contribute.live-video.net", true, "app", "live_1"));
    let names: Vec<String> = accounts.servers().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["Near", "Default", "Far"]);
    // A server that the user chose is what they want.
    let own = Destination { server: "rtmps://far.contribute.live-video.net/app".into(), ..to(Platform::Twitch) };
    assert_eq!(accounts.door(&own).unwrap().open().unwrap().0.host, "far.contribute.live-video.net");
    // With a key of the user's own, only the server is looked for.
    let by_key = Destination { account: false, sealed: secret::seal("own").unwrap(), ..to(Platform::Twitch) };
    assert_eq!(accounts.door(&by_key).unwrap().open().unwrap().1, "own");
    assert!(accounts.door(&Destination { account: false, ..to(Platform::Kick) }).is_none());
    std::fs::remove_file(file("near")).unwrap();
}

#[test]
fn kick_says_where_the_stream_goes_but_not_without_encryption() {
    let web = Arc::new(Pretend::default());
    let accounts = open("kick", &web);
    Pretend::log_in(&accounts, Platform::Kick, "7", "streamer");
    let channels = "GET https://api.kick.com/public/v1/channels";
    web.answer(channels, 200, json!({ "data": [{ "stream": { "url": "rtmps://x.global-contribute.live-video.net/", "key": "sk_1" } }] }));
    web.answer(channels, 200, json!({ "data": [{ "stream": { "url": "rtmp://x.global-contribute.live-video.net/app", "key": "sk_1" } }] }));
    let door = accounts.door(&to(Platform::Kick)).unwrap();
    let (address, key) = door.open().unwrap();
    assert_eq!((address.host.as_str(), address.app.as_str(), key.as_str()), ("x.global-contribute.live-video.net", "app", "sk_1"));
    assert!(door.open().unwrap_err().contains("not encrypted"));
    assert_eq!(accounts.kick_chat().as_deref(), Some("https://kick.com/popout/streamer/chat"));
    std::fs::remove_file(file("kick")).unwrap();
}

#[test]
fn a_broadcast_is_made_at_youtube_and_taken_back_if_nothing_came_of_it() {
    let web = Arc::new(Pretend::default());
    let accounts = open("broadcast", &web);
    Pretend::log_in(&accounts, Platform::YouTube, "UC1", "Channel");
    let api = "https://youtube.googleapis.com/youtube/v3";
    let stream = json!({ "id": "s1", "snippet": { "title": "Umbercast" }, "cdn": { "ingestionType": "rtmp", "ingestionInfo": { "rtmpsIngestionAddress": "rtmps://a.rtmps.youtube.com/live2", "streamName": "yt-key" } } });
    web.answer(&format!("GET {api}/liveStreams"), 200, json!({ "items": [] }));
    web.answer(&format!("POST {api}/liveStreams"), 200, stream);
    web.answer(&format!("GET {api}/liveBroadcasts?part=id%2Csnippet%2CcontentDetails&broadcastStatus=active"), 200, json!({ "items": [] }));
    let upcoming = format!("GET {api}/liveBroadcasts?part=id%2Csnippet%2CcontentDetails&broadcastStatus=upcoming");
    web.answer(&upcoming, 200, json!({ "items": [] }));
    web.answer(&format!("POST {api}/liveBroadcasts?"), 200, json!({ "id": "b1" }));
    web.answer(&format!("POST {api}/liveBroadcasts/bind?id=b1&streamId=s1"), 200, json!({ "id": "b1" }));
    web.answer(&format!("DELETE {api}/liveBroadcasts?id=b1"), 204, json!(null));
    let door = accounts.door(&to(Platform::YouTube)).unwrap();
    let (address, key) = door.open().unwrap();
    assert_eq!((address.host.as_str(), key.as_str()), ("a.rtmps.youtube.com", "yt-key"));
    let made = web.heard(&format!("POST {api}/liveBroadcasts?")).remove(0);
    assert!(made.contains("\"title\":\"A new show\"") && made.contains("\"privacyStatus\":\"unlisted\"") && made.contains("\"enableAutoStart\":true"), "{made}");
    // It never began: nobody should see it announced.
    web.forget(&upcoming);
    web.answer(&upcoming, 200, json!({ "items": [{ "id": "b1", "contentDetails": { "boundStreamId": "s1" } }] }));
    door.close();
    door.close();
    assert_eq!(web.heard(&format!("DELETE {api}/liveBroadcasts?id=b1")).len(), 1);
    // One that the user has made for it at YouTube is taken, and stays.
    assert_eq!(accounts.kept.lock().unwrap().broadcast, None);
    door.open().unwrap();
    door.close();
    assert_eq!((web.heard(&format!("POST {api}/liveBroadcasts?")).len(), web.heard("DELETE").len()), (1, 1));
    std::fs::remove_file(file("broadcast")).unwrap();
}

#[test]
fn a_text_from_outside_is_one_line_without_tricks() {
    assert_eq!(clean("  a\r\n\tb\u{202E}c\u{200B}  ", 20), "a bc");
    assert_eq!(clean("👨‍👩‍👧 ok", 20), "👨‍👩‍👧 ok");
    assert_eq!((clean("abcdef", 4), clean("\u{200B}", 4)), ("abc…".into(), String::new()));
}
