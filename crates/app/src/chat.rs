//! One chat for all platforms, and one list of what happens at them: who follows, subscribes, gives something or
//! brings viewers along.
//!
//! Twitch tells all of it as it happens: <https://dev.twitch.tv/docs/eventsub/>. YouTube has to be asked every few
//! seconds: <https://developers.google.com/youtube/v3/live/docs/liveChatMessages>. Kick tells programs on a user's
//! computer nothing, it only takes what is written: <https://docs.kick.com/apis/chat>.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use umbercast_win::clock;
use umbercast_win::web::Request;

use crate::accounts::{Accounts, Ear, Trouble, clean};
use crate::settings::Platform;

/// How many messages are kept, and how many while the user reads older ones.
const KEPT: usize = 400;
const MOST: usize = 2000;
const HAPPENINGS: usize = 200;
/// The longest text that is shown.
const LONGEST: usize = 500;
const TWITCH: &str = "wss://eventsub.wss.twitch.tv/ws";
const SUBSCRIPTIONS: &str = "https://api.twitch.tv/helix/eventsub/subscriptions";
/// YouTube lets a program ask for so much a day that this is enough for about seven hours: first often, then less.
const OFTEN: Duration = Duration::from_secs(8);
const SELDOM: Duration = Duration::from_secs(25);
const OFTEN_TIMES: u32 = 1200;

#[derive(Clone, PartialEq, Debug)]
pub struct Message {
    pub platform: Platform,
    pub time: String,
    pub name: String,
    pub color: Option<[u8; 3]>,
    /// What the writer is in the channel, if anything.
    pub role: &'static str,
    pub text: String,
    /// It is not from anybody: a text of the user's that did not arrive.
    pub failed: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Happening {
    pub platform: Platform,
    pub time: String,
    pub name: String,
    pub what: String,
}

/// What was said and what happened, up to now.
#[derive(Default)]
pub struct Said {
    pub messages: VecDeque<Message>,
    /// The newest one is the first.
    pub happenings: VecDeque<Happening>,
    /// What stands in the way at a platform.
    pub troubles: HashMap<Platform, String>,
    /// The user reads older ones, which should stay where they are.
    pub held: bool,
    /// Some come twice, from a platform or because they were written here.
    seen: HashSet<String>,
    order: VecDeque<String>,
}

impl Said {
    fn is_new(&mut self, id: &str) -> bool {
        if id.is_empty() {
            return true;
        }
        if !self.seen.insert(id.to_owned()) {
            return false;
        }
        self.order.push_back(id.to_owned());
        if self.order.len() > 2 * MOST {
            self.order.pop_front().iter().for_each(|old| _ = self.seen.remove(old));
        }
        true
    }

    fn say(&mut self, id: &str, message: Message) {
        if self.is_new(id) {
            self.messages.push_back(message);
            let most = if self.held { MOST } else { KEPT };
            self.messages.drain(..self.messages.len().saturating_sub(most));
        }
    }

    fn happen(&mut self, id: &str, platform: Platform, name: &str, what: String) {
        if self.is_new(id) {
            self.happenings.push_front(Happening { platform, time: now(), name: clean(name, 60), what });
            self.happenings.truncate(HAPPENINGS);
        }
    }
}

fn now() -> String {
    let date = clock::date();
    format!("{:02}:{:02}", date.hour, date.minute)
}

/// What the threads know together.
struct Shared {
    accounts: Arc<Accounts>,
    said: Mutex<Said>,
    /// The chat of the broadcast that is live at YouTube.
    youtube: Mutex<Option<String>>,
}

pub struct Room {
    shared: Arc<Shared>,
    /// Those that are listened to: for whom, and how to end it.
    ears: HashMap<Platform, (String, Arc<AtomicBool>)>,
    writer: Option<Sender<(Platform, String)>>,
}

impl Room {
    pub fn new(accounts: Arc<Accounts>) -> Self {
        Self { shared: Arc::new(Shared { accounts, said: Mutex::default(), youtube: Mutex::default() }), ears: HashMap::new(), writer: None }
    }

    pub fn said(&self) -> std::sync::MutexGuard<'_, Said> {
        self.shared.said.lock().unwrap()
    }

    /// Listens to the platforms where the user is logged in, while that is `wanted`.
    pub fn listen(&mut self, wanted: bool) {
        for (platform, work) in [(Platform::Twitch, twitch as fn(&Listener) -> Trouble), (Platform::YouTube, youtube)] {
            let user = self.shared.accounts.user(platform).filter(|_| wanted);
            if self.ears.get(&platform).map(|(of, _)| of) == user.as_ref() {
                continue;
            }
            if let Some((_, stop)) = self.ears.remove(&platform) {
                stop.store(true, Ordering::Relaxed);
                self.said().troubles.remove(&platform);
            }
            let Some(user) = user else { continue };
            let stop = Arc::new(AtomicBool::new(false));
            self.ears.insert(platform, (user.clone(), stop.clone()));
            let listener = Listener { shared: self.shared.clone(), platform, user, stop };
            thread::spawn(move || listener.run(work));
        }
    }

    /// Writes a text to the chats of these platforms, one after the other.
    pub fn say(&mut self, to: &[Platform], text: &str) {
        let shared = &self.shared;
        let writer = self.writer.get_or_insert_with(|| {
            let (writer, texts) = channel::<(Platform, String)>();
            let shared = shared.clone();
            thread::spawn(move || texts.into_iter().for_each(|(platform, text)| shared.write(platform, &text)));
            writer
        });
        to.iter().for_each(|platform| _ = writer.send((*platform, text.to_owned())));
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.ears.values().for_each(|(_, stop)| stop.store(true, Ordering::Relaxed));
    }
}

/// The longest text that a platform takes.
pub fn longest(platform: Platform) -> usize {
    if platform == Platform::YouTube { 200 } else { 500 }
}

fn letters(value: &Value, most: usize) -> String {
    clean(value.as_str().unwrap_or_default(), most)
}

fn number(value: &Value) -> u64 {
    value.as_u64().or_else(|| value.as_str()?.parse().ok()).unwrap_or(0)
}

impl Shared {
    fn write(&self, platform: Platform, text: &str) {
        let text = clean(text, longest(platform) + 1);
        let message = |text: String, failed: bool| {
            let name = self.accounts.name(platform).map(|(name, _)| name).unwrap_or_default();
            Message { platform, time: now(), name, color: None, role: "Host", text, failed }
        };
        let id = match platform {
            Platform::Twitch => self.write_twitch(&text),
            Platform::YouTube => self.write_youtube(&text),
            _ => self.write_kick(&text),
        };
        let mut said = self.said.lock().unwrap();
        match id {
            // Twitch and YouTube also tell it as they do those of others.
            Ok(id) => said.say(&id, message(text, false)),
            Err(why) => said.say("", message(format!("Not sent to {}: {why}", platform.name()), true)),
        }
    }

    fn write_twitch(&self, text: &str) -> Result<String, Trouble> {
        let user = self.accounts.user(Platform::Twitch).ok_or(Trouble::LoggedOut(Platform::Twitch))?;
        let body = json!({ "broadcaster_id": user, "sender_id": user, "message": text });
        let given = self.accounts.ask(Platform::Twitch, Request::post("https://api.twitch.tv/helix/chat/messages").json(body.to_string()))?;
        let sent = &given["data"][0];
        if sent["is_sent"] == false {
            let why = letters(&sent["drop_reason"]["message"], 200);
            return Err(Trouble::Refused(200, if why.is_empty() { "Twitch did not take it".into() } else { why }));
        }
        Ok(letters(&sent["message_id"], 100))
    }

    fn write_youtube(&self, text: &str) -> Result<String, Trouble> {
        let known = self.youtube.lock().unwrap().clone();
        let chat = known.map_or_else(|| crate::accounts::youtube_chat(&self.accounts), |chat| Ok(Some(chat)))?;
        let chat = chat.ok_or_else(|| Trouble::Refused(404, "there is only a chat while you are live there".into()))?;
        let body = json!({ "snippet": { "liveChatId": chat, "type": "textMessageEvent", "textMessageDetails": { "messageText": text } } });
        Ok(letters(&self.accounts.tell_youtube("liveChat/messages", &[("part", "snippet")], &body)?["id"], 300))
    }

    fn write_kick(&self, text: &str) -> Result<String, Trouble> {
        let user = self.accounts.user(Platform::Kick).and_then(|user| user.parse::<u64>().ok()).ok_or(Trouble::LoggedOut(Platform::Kick))?;
        let body = json!({ "type": "user", "broadcaster_user_id": user, "content": text });
        let given = self.accounts.ask(Platform::Kick, Request::post("https://api.kick.com/public/v1/chat").json(body.to_string()))?;
        if given["data"]["is_sent"] == false { Err(Trouble::Refused(200, "Kick did not take it".into())) } else { Ok(letters(&given["data"]["message_id"], 100)) }
    }
}

/// Listens to one platform, on a thread of its own.
struct Listener {
    shared: Arc<Shared>,
    platform: Platform,
    user: String,
    stop: Arc<AtomicBool>,
}

impl Listener {
    fn run(&self, work: fn(&Self) -> Trouble) {
        let mut pause = Duration::from_secs(2);
        while !self.stopped() {
            let since = Instant::now();
            let trouble = work(self);
            if self.stopped() {
                break;
            }
            self.trouble(Some(format!("{}: {trouble}", self.platform.name())));
            // One that has worked for a while begins anew.
            pause = if since.elapsed() > Duration::from_secs(120) { Duration::from_secs(2) } else { (pause * 2).min(Duration::from_secs(120)) };
            self.rest(pause);
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Waits. Returns whether it should go on.
    fn rest(&self, long: Duration) -> bool {
        let until = Instant::now() + long;
        while !self.stopped() && Instant::now() < until {
            thread::sleep(Duration::from_millis(100).min(until.saturating_duration_since(Instant::now())));
        }
        !self.stopped()
    }

    fn said(&self) -> std::sync::MutexGuard<'_, Said> {
        self.shared.said.lock().unwrap()
    }

    fn trouble(&self, what: Option<String>) {
        // Another one may listen there by now.
        if !self.stopped() {
            let mut said = self.said();
            match what {
                Some(what) => said.troubles.insert(self.platform, what),
                None => said.troubles.remove(&self.platform),
            };
        }
    }
}

/// Listens to Twitch until something goes wrong.
fn twitch(of: &Listener) -> Trouble {
    let gone = Trouble::Unreachable;
    let (mut ear, mut patience, id) = match greeted(of, TWITCH) {
        Ok(open) => open,
        Err(why) => return gone(why),
    };
    match subscribe(of, &id) {
        Ok(left_out) => of.trouble(left_out),
        Err(e) => return e,
    }
    let mut last = Instant::now();
    while !of.stopped() {
        let text = match ear.read(Duration::from_millis(300)) {
            Ok(Some(text)) => text,
            Ok(None) if last.elapsed() > patience => return gone("it says nothing any more".into()),
            Ok(None) => continue,
            Err(why) => return gone(why),
        };
        last = Instant::now();
        let told: Value = serde_json::from_str(&text).unwrap_or_default();
        match told["metadata"]["message_type"].as_str() {
            Some("notification") => heard(&mut of.said(), &told),
            Some("session_reconnect") => {
                // It moves: what is subscribed to comes along, and the old one goes on until the new one is there.
                let to = told["payload"]["session"]["reconnect_url"].as_str().unwrap_or_default();
                let host = to.strip_prefix("wss://").and_then(|rest| rest.split(['/', '?', ':']).next()).unwrap_or_default();
                if !host.ends_with(".twitch.tv") {
                    return gone("it named a server that is not its own".into());
                }
                match greeted(of, to) {
                    Ok(open) => (ear, patience, _) = open,
                    Err(why) => return gone(why),
                }
            }
            Some("revocation") => return gone("it does not tell the chat any more. Disconnect your account and connect it again: Settings, Stream.".into()),
            _ => {}
        }
    }
    gone(String::new())
}

/// Opens a connection to Twitch. Returns it with how long it may be silent, and its name.
fn greeted(of: &Listener, url: &str) -> Result<(Box<dyn Ear>, Duration, String), String> {
    let ear = of.shared.accounts.listen(url)?;
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until && !of.stopped() {
        let Some(text) = ear.read(Duration::from_millis(300))? else { continue };
        let told: Value = serde_json::from_str(&text).unwrap_or_default();
        if told["metadata"]["message_type"] == "session_welcome" {
            let session = &told["payload"]["session"];
            let silent = session["keepalive_timeout_seconds"].as_u64().unwrap_or(10).clamp(5, 600);
            return Ok((ear, Duration::from_secs(silent + 5), session["id"].as_str().unwrap_or_default().to_owned()));
        }
    }
    Err("it does not answer".into())
}

/// Asks for the chat and all that happens. Returns what is wrong if only a part of it comes.
fn subscribe(of: &Listener, session: &str) -> Result<Option<String>, Trouble> {
    let user = of.user.as_str();
    let mut left_out = None;
    let all = [
        ("channel.chat.message", "1", json!({ "broadcaster_user_id": user, "user_id": user })),
        ("channel.follow", "2", json!({ "broadcaster_user_id": user, "moderator_user_id": user })),
        ("channel.subscribe", "1", json!({ "broadcaster_user_id": user })),
        ("channel.subscription.gift", "1", json!({ "broadcaster_user_id": user })),
        ("channel.subscription.message", "1", json!({ "broadcaster_user_id": user })),
        ("channel.cheer", "1", json!({ "broadcaster_user_id": user })),
        ("channel.raid", "1", json!({ "to_broadcaster_user_id": user })),
    ];
    for (n, (kind, version, condition)) in all.into_iter().enumerate() {
        let body = json!({ "type": kind, "version": version, "condition": condition, "transport": { "method": "websocket", "session_id": session } });
        match of.shared.accounts.ask(Platform::Twitch, Request::post(SUBSCRIPTIONS).json(body.to_string())) {
            Ok(_) => {}
            // Not every channel has subscribers, for one.
            Err(Trouble::Refused(_, why)) if n > 0 => left_out = Some(format!("Some of what happens at Twitch is not shown: {why}")),
            Err(e) => return Err(e),
        }
    }
    Ok(left_out)
}

/// What the writer is, from the badges beside the name.
fn role(badges: &Value) -> &'static str {
    let has = |what: &str| badges.as_array().into_iter().flatten().any(|b| b["set_id"] == what);
    let roles = [("broadcaster", "Host"), ("moderator", "Mod"), ("vip", "VIP"), ("subscriber", "Sub"), ("founder", "Sub")];
    roles.into_iter().find(|(what, _)| has(what)).map_or("", |(_, role)| role)
}

/// `#RRGGBB` as a colour.
fn color(text: &Value) -> Option<[u8; 3]> {
    let hex = u32::from_str_radix(text.as_str()?.strip_prefix('#').filter(|hex| hex.len() == 6)?, 16).ok()?;
    let [_, rgb @ ..] = hex.to_be_bytes();
    Some(rgb)
}

fn many(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// What somebody did, and what they wrote with it.
fn with(what: String, text: &Value) -> String {
    let text = letters(text, LONGEST);
    if text.is_empty() { what } else { format!("{what}: {text}") }
}

/// Something that Twitch tells.
fn heard(said: &mut Said, told: &Value) {
    let event = &told["payload"]["event"];
    let id = told["metadata"]["message_id"].as_str().unwrap_or_default();
    let who = if event["is_anonymous"] == true { "Somebody" } else { event["user_name"].as_str().unwrap_or("Somebody") };
    let tier = || match event["tier"].as_str() {
        Some("2000") => " (Tier 2)",
        Some("3000") => " (Tier 3)",
        _ => "",
    };
    let what = match told["metadata"]["subscription_type"].as_str().unwrap_or_default() {
        "channel.chat.message" => {
            let message = Message {
                platform: Platform::Twitch,
                time: now(),
                name: letters(&event["chatter_user_name"], 60),
                color: color(&event["color"]),
                role: role(&event["badges"]),
                text: letters(&event["message"]["text"], LONGEST),
                failed: false,
            };
            return said.say(event["message_id"].as_str().unwrap_or_default(), message);
        }
        "channel.follow" => "follows you".to_owned(),
        // Who gives them is told by itself, with how many there were.
        "channel.subscribe" if event["is_gift"] == true => return,
        "channel.subscribe" => format!("subscribed{}", tier()),
        "channel.subscription.gift" => format!("gave away {}{}", many(number(&event["total"]), "subscription"), tier()),
        "channel.subscription.message" => with(format!("is subscribed for {}{}", many(number(&event["cumulative_months"]), "month"), tier()), &event["message"]["text"]),
        "channel.cheer" => with(format!("cheered {}", many(number(&event["bits"]), "bit")), &event["message"]),
        "channel.raid" => {
            let what = format!("raids you with {}", many(number(&event["viewers"]), "viewer"));
            return said.happen(id, Platform::Twitch, event["from_broadcaster_user_name"].as_str().unwrap_or("Somebody"), what);
        }
        _ => return,
    };
    said.happen(id, Platform::Twitch, who, what);
}

/// Listens to YouTube until something goes wrong.
fn youtube(of: &Listener) -> Trouble {
    let mut times = 0;
    while !of.stopped() {
        let chat = match crate::accounts::youtube_chat(&of.shared.accounts) {
            Ok(chat) => chat,
            Err(e) => return tired(of, e),
        };
        of.shared.youtube.lock().unwrap().clone_from(&chat);
        let Some(chat) = chat else {
            of.trouble(Some("The chat at YouTube begins when you are live there.".into()));
            of.rest(Duration::from_secs(30));
            continue;
        };
        of.trouble(None);
        let mut page = String::new();
        while !of.stopped() {
            let mut pairs = vec![("liveChatId", chat.as_str()), ("part", "id,snippet,authorDetails"), ("maxResults", "200")];
            if !page.is_empty() {
                pairs.push(("pageToken", &page));
            }
            let given = match of.shared.accounts.youtube("liveChat/messages", &pairs) {
                Ok(given) => given,
                // It is over, which is also said in this way.
                Err(Trouble::Refused(404, _)) => break,
                Err(Trouble::Refused(403, why)) if why.contains("no longer live") => break,
                Err(e) => return tired(of, e),
            };
            {
                let mut said = of.said();
                given["items"].as_array().into_iter().flatten().for_each(|item| told(&mut said, item));
            }
            if !given["offlineAt"].is_null() {
                break;
            }
            page = given["nextPageToken"].as_str().unwrap_or_default().to_owned();
            times += 1;
            let least = if times < OFTEN_TIMES { OFTEN } else { SELDOM };
            of.rest(least.max(Duration::from_millis(given["pollingIntervalMillis"].as_u64().unwrap_or(0).min(120_000))));
        }
        *of.shared.youtube.lock().unwrap() = None;
        of.rest(Duration::from_secs(10));
    }
    Trouble::Unreachable(String::new())
}

/// If a program has asked for too much today, it makes no sense to try again soon.
fn tired(of: &Listener, trouble: Trouble) -> Trouble {
    if !matches!(&trouble, Trouble::Refused(403, why) if why.contains("quota")) {
        return trouble;
    }
    of.trouble(Some("YouTube answers no more questions of your app today. Its chat comes back tomorrow; until then it is in YouTube Studio.".into()));
    of.rest(Duration::from_secs(1800));
    trouble
}

/// Something in the chat of YouTube.
fn told(said: &mut Said, item: &Value) {
    let (what, who) = (&item["snippet"], &item["authorDetails"]);
    let id = item["id"].as_str().unwrap_or_default();
    let name = who["displayName"].as_str().unwrap_or("Somebody");
    let happened = match what["type"].as_str().unwrap_or_default() {
        "textMessageEvent" => {
            let roles = [("isChatOwner", "Host"), ("isChatModerator", "Mod"), ("isChatSponsor", "Member")];
            let role = roles.into_iter().find(|(is, _)| who[*is] == true).map_or("", |(_, role)| role);
            let message = Message { platform: Platform::YouTube, time: now(), name: clean(name, 60), color: None, role, text: letters(&what["displayMessage"], LONGEST), failed: false };
            return said.say(id, message);
        }
        "superChatEvent" => with(format!("gave {}", letters(&what["superChatDetails"]["amountDisplayString"], 30)), &what["superChatDetails"]["userComment"]),
        "superStickerEvent" => format!("gave {} with a sticker", letters(&what["superStickerDetails"]["amountDisplayString"], 30)),
        "newSponsorEvent" => "is a member now".to_owned(),
        "memberMilestoneChatEvent" => {
            let details = &what["memberMilestoneChatDetails"];
            with(format!("is a member for {}", many(number(&details["memberMonth"]), "month")), &details["userComment"])
        }
        "membershipGiftingEvent" => format!("gave away {}", many(number(&what["membershipGiftingDetails"]["giftMembershipsCount"]), "membership")),
        _ => return,
    };
    said.happen(id, Platform::YouTube, name, happened);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::accounts::tests::{Pretend, until};

    fn room(name: &str, platforms: &[Platform]) -> (Arc<Pretend>, Room, PathBuf) {
        let web = Arc::new(Pretend::default());
        let file = std::env::temp_dir().join(format!("umbercast-chat-{name}-{}.dat", std::process::id()));
        let accounts = Accounts::open(file.clone(), web.clone(), &mut Vec::new());
        platforms.iter().for_each(|p| Pretend::log_in(&accounts, *p, "42", "streamer"));
        (web, Room::new(accounts), file)
    }

    fn welcome(session: &str) -> String {
        json!({ "metadata": { "message_type": "session_welcome" }, "payload": { "session": { "id": session, "keepalive_timeout_seconds": 10 } } }).to_string()
    }

    fn event(id: &str, kind: &str, event: Value) -> String {
        json!({ "metadata": { "message_id": id, "message_type": "notification", "subscription_type": kind }, "payload": { "event": event } }).to_string()
    }

    fn chat(id: &str, text: &str) -> String {
        event(&format!("n{id}"), "channel.chat.message", json!({ "message_id": id, "chatter_user_name": "Viewer", "color": "#1E90FF", "badges": [{ "set_id": "subscriber" }, { "set_id": "moderator" }], "message": { "text": text } }))
    }

    fn texts(room: &Room) -> Vec<String> {
        room.said().messages.iter().map(|m| m.text.clone()).collect()
    }

    fn happened(room: &Room) -> Vec<String> {
        room.said().happenings.iter().rev().map(|h| format!("{} {}", h.name, h.what)).collect()
    }

    #[test]
    fn twitch_tells_its_chat_and_what_happens() {
        let (web, mut room, file) = room("twitch", &[Platform::Twitch]);
        web.answer(&format!("POST {SUBSCRIPTIONS}"), 202, json!({}));
        let line = web.line(TWITCH);
        line.send(welcome("s-1")).unwrap();
        room.listen(true);
        until("subscribed", || web.heard(&format!("POST {SUBSCRIPTIONS}")).len() == 7);
        let asked = web.heard(&format!("POST {SUBSCRIPTIONS}"));
        assert!(asked.iter().all(|a| a.contains("\"session_id\":\"s-1\"") && a.contains("Bearer access-1")), "{asked:?}");
        assert!(asked[0].contains("channel.chat.message") && asked[0].contains("\"user_id\":\"42\""));
        for text in [
            chat("1", "hello\n\u{202E}there"),
            chat("1", "hello\nthere"),
            event("a", "channel.follow", json!({ "user_name": "Ann" })),
            event("a", "channel.follow", json!({ "user_name": "Ann" })),
            event("b", "channel.subscribe", json!({ "user_name": "Ben", "tier": "2000", "is_gift": false })),
            event("c", "channel.subscribe", json!({ "user_name": "Cat", "tier": "1000", "is_gift": true })),
            event("d", "channel.subscription.gift", json!({ "user_name": "Dan", "tier": "1000", "total": 1, "is_anonymous": false })),
            event("e", "channel.subscription.message", json!({ "user_name": "Eve", "tier": "1000", "cumulative_months": 7, "message": { "text": "still here" } })),
            event("f", "channel.cheer", json!({ "user_name": null, "is_anonymous": true, "bits": 100, "message": "" })),
            event("g", "channel.raid", json!({ "from_broadcaster_user_name": "Gus", "viewers": 12 })),
            "not json".into(),
        ] {
            line.send(text).unwrap();
        }
        until("all is there", || room.said().happenings.len() == 6);
        assert_eq!(happened(&room), ["Ann follows you", "Ben subscribed (Tier 2)", "Dan gave away 1 subscription", "Eve is subscribed for 7 months: still here", "Somebody cheered 100 bits", "Gus raids you with 12 viewers"]);
        let first = room.said().messages[0].clone();
        assert_eq!((room.said().messages.len(), first.text.as_str(), first.name.as_str(), first.color, first.role), (1, "hello there", "Viewer", Some([0x1E, 0x90, 0xFF]), "Mod"));
        // Twitch moves it to another server: nothing is lost, and nothing is asked for again.
        let new = web.line("wss://cell-a.eventsub.wss.twitch.tv/ws?challenge=1");
        new.send(welcome("s-1")).unwrap();
        line.send(json!({ "metadata": { "message_type": "session_reconnect" }, "payload": { "session": { "reconnect_url": "wss://cell-a.eventsub.wss.twitch.tv/ws?challenge=1" } } }).to_string()).unwrap();
        new.send(chat("2", "after")).unwrap();
        until("it goes on", || room.said().messages.len() == 2);
        assert_eq!(web.heard(&format!("POST {SUBSCRIPTIONS}")).len(), 7);
        // Nobody looks any more.
        room.listen(false);
        until("it has ended", || new.send(String::new()).is_err());
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn nothing_goes_to_a_server_that_is_not_twitchs() {
        let (web, mut room, file) = room("moved", &[Platform::Twitch]);
        web.answer(&format!("POST {SUBSCRIPTIONS}"), 202, json!({}));
        web.answer(&format!("POST {SUBSCRIPTIONS}"), 403, json!({ "message": "missing scope" }));
        let line = web.line(TWITCH);
        line.send(welcome("s")).unwrap();
        room.listen(true);
        let trouble = |room: &Room| room.said().troubles.get(&Platform::Twitch).cloned().unwrap_or_default();
        until("a part is left out", || trouble(&room) == "Some of what happens at Twitch is not shown: missing scope");
        let evil = web.line("wss://twitch.tv.evil.example/ws");
        line.send(json!({ "metadata": { "message_type": "session_reconnect" }, "payload": { "session": { "reconnect_url": "wss://twitch.tv.evil.example/ws" } } }).to_string()).unwrap();
        until("it is said", || trouble(&room) == "Twitch: it named a server that is not its own");
        assert!(evil.send(String::new()).is_ok(), "nobody took this line");
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn youtube_is_asked_while_a_broadcast_is_live() {
        let (web, mut room, file) = room("youtube", &[Platform::YouTube]);
        let api = "https://youtube.googleapis.com/youtube/v3";
        web.answer(&format!("GET {api}/liveBroadcasts"), 200, json!({ "items": [{ "id": "b", "snippet": { "liveChatId": "c-1" } }] }));
        let item = |id: &str, kind: &str, more: Value| {
            let mut snippet = json!({ "type": kind });
            snippet.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            json!({ "id": id, "snippet": snippet, "authorDetails": { "displayName": "Zoe", "isChatSponsor": true } })
        };
        web.answer(&format!("GET {api}/liveChat/messages"), 200, json!({ "nextPageToken": "p2", "pollingIntervalMillis": 10, "items": [
            item("1", "textMessageEvent", json!({ "displayMessage": "hi" })),
            item("2", "superChatEvent", json!({ "superChatDetails": { "amountDisplayString": "$5.00", "userComment": "nice" } })),
            item("3", "memberMilestoneChatEvent", json!({ "memberMilestoneChatDetails": { "memberMonth": 1, "userComment": "" } })),
            item("4", "membershipGiftingEvent", json!({ "membershipGiftingDetails": { "giftMembershipsCount": 5 } })),
            item("5", "messageDeletedEvent", json!({})),
        ] }));
        room.listen(true);
        until("all is there", || room.said().happenings.len() == 3);
        assert_eq!(happened(&room), ["Zoe gave $5.00: nice", "Zoe is a member for 1 month", "Zoe gave away 5 memberships"]);
        assert_eq!((texts(&room), room.said().messages[0].role), (vec!["hi".to_owned()], "Member"));
        // What is written here is there at once, and not a second time when YouTube tells it.
        web.answer(&format!("POST {api}/liveChat/messages"), 200, json!({ "id": "9" }));
        room.say(&[Platform::YouTube], "  welcome  ");
        until("written", || room.said().messages.len() == 2);
        assert!(web.heard(&format!("POST {api}/liveChat/messages"))[0].contains("\"liveChatId\":\"c-1\"") && texts(&room)[1] == "welcome");
        told(&mut room.said(), &item("9", "textMessageEvent", json!({ "displayMessage": "welcome" })));
        assert_eq!(room.said().messages.len(), 2);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_text_goes_where_it_should_and_one_that_is_refused_is_said() {
        let (web, mut room, file) = room("write", &[Platform::Twitch, Platform::Kick]);
        web.answer("POST https://api.twitch.tv/helix/chat/messages", 200, json!({ "data": [{ "message_id": "t1", "is_sent": true }] }));
        web.answer("POST https://api.twitch.tv/helix/chat/messages", 200, json!({ "data": [{ "message_id": "", "is_sent": false, "drop_reason": { "message": "Your message was held" } }] }));
        web.answer("POST https://api.kick.com/public/v1/chat", 200, json!({ "data": { "is_sent": true, "message_id": "k1" } }));
        room.say(&[Platform::Twitch, Platform::Kick], "hello");
        until("both", || room.said().messages.len() == 2);
        let from: Vec<(Platform, bool)> = room.said().messages.iter().map(|m| (m.platform, m.failed)).collect();
        assert_eq!(from, [(Platform::Twitch, false), (Platform::Kick, false)]);
        assert!(web.heard("POST https://api.kick.com")[0].contains("\"broadcaster_user_id\":42"));
        room.say(&[Platform::Twitch], "again");
        until("refused", || room.said().messages.len() == 3);
        assert!(room.said().messages[2].failed && texts(&room)[2] == "Not sent to Twitch: Your message was held");
        assert_eq!(web.heard("POST https://api.kick.com").len(), 1, "only where it should go");
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn old_messages_go_unless_they_are_read() {
        let mut said = Said::default();
        let message = |n: usize| Message { platform: Platform::Twitch, time: String::new(), name: String::new(), color: None, role: "", text: n.to_string(), failed: false };
        (0..KEPT + 10).for_each(|n| said.say(&n.to_string(), message(n)));
        assert_eq!((said.messages.len(), said.messages[0].text.as_str()), (KEPT, "10"));
        said.held = true;
        (0..5000).for_each(|n| said.say(&format!("x{n}"), message(n)));
        assert!(said.messages.len() == MOST && said.seen.len() == said.order.len() && said.seen.len() <= 2 * MOST);
    }
}
