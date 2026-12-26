//! Lets programs on this computer control Umbercast, such as those for a Stream Deck. They speak the protocol of
//! OBS' WebSocket, version 5. Nobody else can: it only listens to this computer, wants a password, and pages in a
//! browser are sent away.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use umbercast_core::pack::{pack, unpack};
use umbercast_core::ws::{BINARY, CLOSE, Ear, Heard, PONG, TEXT, base64, frame};
use umbercast_win::web::{random, sha1, sha256};

/// Until a program has said who it is, and until Umbercast has done what it was asked for.
const PATIENCE: Duration = Duration::from_secs(10);
/// How many can be there at once.
const MOST: usize = 16;
/// The most that one message has, in bytes.
const LARGEST: usize = 1 << 20;
/// How many messages can wait for a program that does not read them.
const QUEUE: usize = 1024;

/// The OBS and the WebSocket whose requests are known here. Programs look at them to see what they can ask for.
pub const VERSION: (&str, &str) = ("32.0.0", "5.6.3");

/// What the numbers of the protocol are called there. Those for errors are in the answers.
pub mod code {
    pub const NOT_READY: u16 = 207;
    pub const UNKNOWN: u16 = 204;
    pub const MISSING: u16 = 300;
    pub const WRONG: u16 = 400;
    pub const TYPE: u16 = 401;
    pub const OUT_OF_RANGE: u16 = 402;
    pub const RUNNING: u16 = 500;
    pub const NOT_RUNNING: u16 = 501;
    pub const PAUSED: u16 = 502;
    pub const NOT_PAUSED: u16 = 503;
    pub const NO_STUDIO: u16 = 506;
    pub const NOT_FOUND: u16 = 600;
    pub const KIND: u16 = 602;
    pub const STATE: u16 = 604;
    pub const FAILED: u16 = 702;
}

/// The groups of events, of which a program takes some.
pub mod group {
    pub const GENERAL: u32 = 1;
    pub const CONFIG: u32 = 1 << 1;
    pub const SCENES: u32 = 1 << 2;
    pub const INPUTS: u32 = 1 << 3;
    pub const TRANSITIONS: u32 = 1 << 4;
    pub const FILTERS: u32 = 1 << 5;
    pub const OUTPUTS: u32 = 1 << 6;
    pub const ITEMS: u32 = 1 << 7;
    pub const MEDIA: u32 = 1 << 8;
    pub const UI: u32 = 1 << 10;
    /// Without those that come many times a second.
    pub const USUAL: u32 = 0xFFF;
}

/// Why not: its number, and in words.
pub type Wrong = (u16, String);

pub enum Reply {
    Now(Value),
    /// Something that takes long: it is not done where the window is drawn.
    Later(Box<dyn FnOnce() -> Result<Value, Wrong> + Send>),
}

pub type Answer = Result<Reply, Wrong>;

/// Something that a program wants.
pub struct Ask {
    pub kind: String,
    pub data: Value,
    answer: Sender<Answer>,
}

impl Ask {
    pub fn answer(self, with: Answer) {
        _ = self.answer.send(with);
    }
}

/// Tells the window that something was asked for.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

struct Session {
    out: SyncSender<(u8, Vec<u8>)>,
    /// The events it takes; none until it has said who it is.
    takes: AtomicU32,
    known: AtomicBool,
    packed: bool,
    socket: TcpStream,
    /// Messages that came and went.
    count: [AtomicU64; 2],
}

impl Session {
    fn tell(&self, op: u8, data: &Value) {
        let all = json!({ "op": op, "d": data });
        let one = if self.packed { (BINARY, pack(&all)) } else { (TEXT, all.to_string().into_bytes()) };
        self.count[1].fetch_add(1, Ordering::Relaxed);
        // It does not read what it gets: it should not fill the memory.
        if self.out.try_send(one).is_err() {
            _ = self.socket.shutdown(Shutdown::Both);
        }
    }

    fn end(&self, why: u16, words: &str) {
        _ = self.out.try_send((CLOSE, [&why.to_be_bytes(), words.as_bytes()].concat()));
    }
}

struct Shared {
    port: u16,
    stop: AtomicBool,
    sessions: Mutex<Vec<Arc<Session>>>,
    /// The password itself is not kept: this is made from it.
    salt: String,
    secret: String,
    /// One attempt after the other: wrong ones take a while.
    door: Mutex<()>,
    asks: SyncSender<Ask>,
    wake: Wake,
}

pub struct Server {
    shared: Arc<Shared>,
    asks: Receiver<Ask>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    /// With port 0 it takes one that is free, for tests.
    pub fn start(port: u16, password: &str, wake: Wake) -> Result<Self, String> {
        // Nobody on the network can reach this address, whatever the firewall says.
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| match e.kind() {
            ErrorKind::AddrInUse => format!("The WebSocket server cannot start: another program uses the port {port}. It may be OBS itself. Close it, or choose another port under Tools."),
            _ => format!("The WebSocket server cannot start: {e}"),
        })?;
        let port = door.local_addr().map_or(port, |a| a.port());
        let salt = base64(&random());
        let secret = base64(&sha256(format!("{password}{salt}").as_bytes()));
        let (asks, asked) = sync_channel(QUEUE);
        let shared = Arc::new(Shared { port, stop: false.into(), sessions: Mutex::default(), salt, secret, door: Mutex::default(), asks, wake });
        let mine = shared.clone();
        let worker = thread::spawn(move || {
            for socket in door.incoming() {
                if mine.stop.load(Ordering::Acquire) {
                    break;
                }
                let (Ok(socket), shared) = (socket, mine.clone()) else { continue };
                if Arc::strong_count(&mine) > MOST + 3 {
                    continue;
                }
                thread::spawn(move || _ = serve(&shared, socket));
            }
        });
        Ok(Self { shared, asks: asked, worker: Some(worker) })
    }

    #[cfg(test)]
    pub fn port(&self) -> u16 {
        self.shared.port
    }

    /// What is asked for and has no answer yet.
    pub fn asked(&self) -> Option<Ask> {
        self.asks.try_recv().ok()
    }

    /// How many programs are there and have said the password.
    pub fn count(&self) -> usize {
        self.shared.sessions.lock().unwrap().iter().filter(|s| s.known.load(Ordering::Relaxed)).count()
    }

    pub fn tell(&self, event: &str, of: u32, data: &Value) {
        self.shared.tell(event, of, data);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.sessions.lock().unwrap().iter().for_each(|s| _ = s.socket.shutdown(Shutdown::Both));
        // It waits for the next program: this is the last one.
        if TcpStream::connect((Ipv4Addr::LOCALHOST, self.shared.port)).is_ok() {
            _ = self.worker.take().map(JoinHandle::join);
        }
    }
}

impl Shared {
    fn tell(&self, event: &str, of: u32, data: &Value) {
        let all = json!({ "eventType": event, "eventIntent": of, "eventData": data });
        self.sessions.lock().unwrap().iter().filter(|s| s.takes.load(Ordering::Relaxed) & of != 0).for_each(|s| s.tell(5, &all));
    }

    /// Whether this is what the password and the riddle make.
    fn lets_in(&self, riddle: &str, answer: &str) -> bool {
        let _turn = self.door.lock().unwrap();
        let wanted = base64(&sha256(format!("{}{riddle}", self.secret).as_bytes()));
        // All of it is looked at, so that the time says nothing about where it differs.
        let differs = wanted.len() != answer.len() || wanted.bytes().zip(answer.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) != 0;
        if differs {
            thread::sleep(Duration::from_secs(1));
        }
        !differs
    }

    /// Has the window do it, and waits until it is done.
    fn ask(&self, session: &Session, kind: &str, data: Value) -> Result<Value, Wrong> {
        match kind {
            "Sleep" => {
                let long = data["sleepMillis"].as_u64().unwrap_or(0).min(50_000);
                let until = Instant::now() + Duration::from_millis(long);
                while let Some(left) = until.checked_duration_since(Instant::now()).filter(|_| !self.stop.load(Ordering::Acquire)) {
                    thread::sleep(left.min(Duration::from_millis(100)));
                }
                return Ok(Value::Null);
            }
            "BroadcastCustomEvent" => {
                let what = data.get("eventData").filter(|d| d.is_object()).ok_or((code::MISSING, "eventData is missing.".to_owned()))?;
                // Each program that is connected gets it.
                if what.to_string().len() > 64 << 10 {
                    return Err((code::OUT_OF_RANGE, "eventData is too long.".to_owned()));
                }
                self.tell("CustomEvent", group::GENERAL, &json!({ "eventData": what }));
                return Ok(Value::Null);
            }
            _ => {}
        }
        let busy = || (code::NOT_READY, "Umbercast is busy.".to_owned());
        let (answer, got) = channel();
        self.asks.try_send(Ask { kind: kind.to_owned(), data, answer }).map_err(|_| busy())?;
        (self.wake)();
        let mut done = match got.recv_timeout(PATIENCE).map_err(|_| busy())?? {
            Reply::Now(value) => value,
            Reply::Later(work) => work()?,
        };
        if let ("GetStats", Some(all)) = (kind, done.as_object_mut()) {
            let [came, went] = &session.count;
            all.insert("webSocketSessionIncomingMessages".into(), came.load(Ordering::Relaxed).into());
            all.insert("webSocketSessionOutgoingMessages".into(), went.load(Ordering::Relaxed).into());
        }
        Ok(done)
    }

    /// Does one request, and says how it went as the protocol wants it. Also returns whether it went well.
    fn done(&self, session: &Session, request: &Value) -> (Map<String, Value>, bool) {
        let kind = request["requestType"].as_str().unwrap_or("");
        let done = if kind.is_empty() { Err((203, "requestType is missing.".into())) } else { self.ask(session, kind, request["requestData"].clone()) };
        let mut out = Map::new();
        out.insert("requestType".into(), kind.into());
        if let Some(id) = request.get("requestId") {
            out.insert("requestId".into(), id.clone());
        }
        let well = done.is_ok();
        let status = match done {
            Ok(value) => {
                if !value.is_null() {
                    out.insert("responseData".into(), value);
                }
                json!({ "result": true, "code": 100 })
            }
            Err((code, why)) => json!({ "result": false, "code": code, "comment": why }),
        };
        out.insert("requestStatus".into(), status);
        (out, well)
    }

    /// Does what a program wants that is let in. An error ends it: with this number, and these words.
    fn hear(&self, session: &Session, op: u64, data: &Value) -> Result<(), (u16, &'static str)> {
        match op {
            1 => Err((4008, "You have said who you are already.")),
            3 => {
                if let Some(takes) = takes(data) {
                    session.takes.store(takes, Ordering::Relaxed);
                }
                session.tell(2, &json!({ "negotiatedRpcVersion": 1 }));
                Ok(())
            }
            6 => {
                session.tell(7, &Value::Object(self.done(session, data).0));
                Ok(())
            }
            8 => {
                let all = data["requests"].as_array().ok_or((4003, "requests is missing."))?;
                let halt = data["haltOnFailure"].as_bool().unwrap_or(false);
                let mut results = Vec::new();
                for request in all {
                    let (result, well) = self.done(session, request);
                    results.push(Value::Object(result));
                    if halt && !well || self.stop.load(Ordering::Acquire) {
                        break;
                    }
                }
                session.tell(9, &json!({ "requestId": data["requestId"], "results": results }));
                Ok(())
            }
            _ => Err((4006, "This op is not known.")),
        }
    }
}

fn takes(data: &Value) -> Option<u32> {
    data["eventSubscriptions"].as_u64().map(|all| all as u32)
}

/// Whether a page at this place may ask: only one of this computer. Programs say nothing, or that they are a file.
fn is_ours(origin: Option<&str>) -> bool {
    let Some(origin) = origin else { return true };
    match origin.split_once("://") {
        Some(("http" | "https", host)) => is_here(host),
        // Pages that hide where they are from say "null".
        Some(("file", _)) => true,
        _ => false,
    }
}

fn is_here(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(name, port)| if port.bytes().all(|b| b.is_ascii_digit()) { name } else { host });
    ["localhost", "127.0.0.1", "[::1]"].contains(&name)
}

/// The beginning of a WebSocket. Returns whether the program wants MessagePack; nothing if it was sent away.
fn shake_hands(mut socket: &TcpStream) -> io::Result<Option<bool>> {
    let (mut head, begun) = (Vec::new(), Instant::now());
    while !head.ends_with(b"\r\n\r\n") {
        let mut one = [0];
        socket.read_exact(&mut one)?;
        head.push(one[0]);
        if head.len() > 8192 || begun.elapsed() > PATIENCE {
            return Ok(None);
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let named = |name: &str| head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim());
    let mut no = |what: &str| {
        write!(socket, "HTTP/1.1 {what}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")?;
        Ok(None)
    };
    // A page can give this address a name of its own, to seem to be from here.
    if !named("Host").is_some_and(is_here) || !is_ours(named("Origin")) {
        return no("403 Forbidden");
    }
    let key = named("Sec-WebSocket-Key").filter(|key| key.len() == 24);
    let upgrade = named("Upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    let (true, true, Some(key)) = (first.starts_with("GET "), upgrade, key) else { return no("400 Bad Request") };
    let kind = named("Sec-WebSocket-Protocol").and_then(|all| all.split(',').map(str::trim).find(|p| ["obswebsocket.json", "obswebsocket.msgpack"].contains(p)));
    let proof = base64(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
    let kind_line = kind.map_or(String::new(), |kind| format!("Sec-WebSocket-Protocol: {kind}\r\n"));
    write!(socket, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {proof}\r\n{kind_line}\r\n")?;
    Ok(Some(kind == Some("obswebsocket.msgpack")))
}

/// Looks after one program, from its first word to its last.
fn serve(shared: &Arc<Shared>, socket: TcpStream) -> io::Result<()> {
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(PATIENCE))?;
    socket.set_write_timeout(Some(PATIENCE))?;
    let Some(packed) = shake_hands(&socket)? else { return Ok(()) };
    let (out, todo) = sync_channel::<(u8, Vec<u8>)>(QUEUE);
    let mut to = socket.try_clone()?;
    let writer = thread::spawn(move || {
        for (kind, bytes) in todo {
            if to.write_all(&frame(kind, &bytes)).is_err() || kind == CLOSE {
                break;
            }
        }
        _ = to.shutdown(Shutdown::Both);
    });
    let session = Arc::new(Session { out, takes: 0.into(), known: false.into(), packed, socket: socket.try_clone()?, count: Default::default() });
    shared.sessions.lock().unwrap().push(session.clone());
    // It may have been told to stop before this one was in the list.
    if !shared.stop.load(Ordering::Acquire) {
        talk(shared, &session, socket);
    }
    shared.sessions.lock().unwrap().retain(|s| !Arc::ptr_eq(s, &session));
    drop(session);
    _ = writer.join();
    Ok(())
}

/// A program that has not said the password yet gets no more time by saying something else.
struct Knocking<'a> {
    socket: TcpStream,
    session: &'a Session,
    /// None once it was let in: from there on it can be silent for as long as it wants.
    until: Option<Instant>,
}

impl Read for Knocking<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if let Some(until) = self.until {
            // Windows keeps this for each handle: set for a clone of the socket, it would do nothing here.
            if self.session.known.load(Ordering::Relaxed) {
                self.until = None;
                self.socket.set_read_timeout(None)?;
            } else {
                let left = until.checked_duration_since(Instant::now()).ok_or(io::ErrorKind::TimedOut)?;
                self.socket.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
            }
        }
        self.socket.read(bytes)
    }
}

fn talk(shared: &Shared, session: &Session, socket: TcpStream) {
    let riddle = base64(&random());
    session.tell(0, &json!({ "obsStudioVersion": VERSION.0, "obsWebSocketVersion": VERSION.1, "rpcVersion": 1, "authentication": { "challenge": riddle, "salt": shared.salt } }));
    let mut ear = Ear::new(io::BufReader::new(Knocking { socket, session, until: Some(Instant::now() + PATIENCE) }), LARGEST);
    while let Ok(heard) = ear.hear() {
        let message = match heard {
            Heard::Text(bytes) if !session.packed => serde_json::from_slice::<Value>(&bytes).ok(),
            Heard::Binary(bytes) if session.packed => unpack(&bytes),
            Heard::Ping(bytes) => {
                _ = session.out.try_send((PONG, bytes));
                continue;
            }
            Heard::Close => return session.end(1000, ""),
            _ => None,
        };
        session.count[0].fetch_add(1, Ordering::Relaxed);
        let Some(message) = message else { return session.end(4002, "This message cannot be read.") };
        let (Some(op), data) = (message["op"].as_u64(), &message["d"]) else { return session.end(4003, "op is missing.") };
        if session.known.load(Ordering::Relaxed) {
            if let Err((why, words)) = shared.hear(session, op, data) {
                return session.end(why, words);
            }
            continue;
        }
        if op != 1 {
            return session.end(4007, "Say who you are first.");
        }
        if data["rpcVersion"].as_u64() != Some(1) {
            return session.end(4010, "Only version 1 is spoken here.");
        }
        if !shared.lets_in(&riddle, data["authentication"].as_str().unwrap_or("")) {
            return session.end(4009, "The password is wrong.");
        }
        session.known.store(true, Ordering::Relaxed);
        session.takes.store(takes(data).unwrap_or(group::USUAL), Ordering::Relaxed);
        session.tell(2, &json!({ "negotiatedRpcVersion": 1 }));
        (shared.wake)();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn who_does_not_say_the_password_gets_no_more_time_by_talking() {
        let door = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut deck = TcpStream::connect(door.local_addr().unwrap()).unwrap();
        let socket = door.accept().unwrap().0;
        let session = Session { out: sync_channel(1).0, takes: 0.into(), known: false.into(), packed: false, socket: socket.try_clone().unwrap(), count: Default::default() };
        let mut ear = Knocking { socket, session: &session, until: Some(Instant::now() + Duration::from_millis(300)) };
        let talks = thread::spawn(move || {
            for _ in 0..30 {
                deck.write_all(&[0]).unwrap();
                thread::sleep(Duration::from_millis(20));
            }
            thread::sleep(Duration::from_millis(700));
            deck.write_all(&[1]).unwrap();
        });
        let begun = Instant::now();
        while ear.read(&mut [0; 9]).is_ok_and(|n| n > 0) {}
        assert!((250..600).contains(&begun.elapsed().as_millis()), "{:?}", begun.elapsed());
        // Let in, it can be silent for longer than that.
        session.known.store(true, Ordering::Relaxed);
        let mut one = [0];
        while one[0] == 0 {
            assert_eq!(ear.read(&mut one).unwrap(), 1);
        }
        talks.join().unwrap();
    }

    /// A program that controls.
    pub struct Deck {
        socket: TcpStream,
        packed: bool,
        next: u32,
        pub events: Vec<Value>,
    }

    fn mask(mut framed: Vec<u8>, long: usize) -> Vec<u8> {
        framed[1] |= 0x80;
        let at = framed.len() - long;
        framed.splice(at..at, [0; 4]);
        framed
    }

    impl Deck {
        /// Knocks with these lines. Nothing if it is sent away.
        fn knock(port: u16, lines: &str) -> Option<Self> {
            let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(socket, "GET / HTTP/1.1\r\n{lines}Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut one = [0];
                socket.read_exact(&mut one).ok()?;
                head.push(one[0]);
            }
            let head = String::from_utf8(head).unwrap();
            // The proof is from the standard.
            head.starts_with("HTTP/1.1 101").then(|| assert!(head.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")))?;
            Some(Self { socket, packed: head.contains("msgpack"), next: 0, events: Vec::new() })
        }

        fn say(&mut self, op: u8, data: &Value) {
            let all = json!({ "op": op, "d": data });
            let (kind, bytes) = if self.packed { (BINARY, pack(&all)) } else { (TEXT, all.to_string().into_bytes()) };
            self.socket.write_all(&mask(frame(kind, &bytes), bytes.len())).unwrap();
        }

        fn hear(&mut self) -> Option<Value> {
            let mut head = [0; 2];
            self.socket.read_exact(&mut head).ok()?;
            let long = match head[1] {
                126 => u64::from(u16::from_be_bytes(self.bytes())),
                127 => u64::from_be_bytes(self.bytes()),
                short => short.into(),
            };
            let mut bytes = vec![0; long as usize];
            self.socket.read_exact(&mut bytes).ok()?;
            match head[0] & 15 {
                CLOSE => Some(json!({ "op": "end", "d": u16::from_be_bytes([bytes[0], bytes[1]]) })),
                BINARY => Some(unpack(&bytes).unwrap()),
                _ => Some(serde_json::from_slice(&bytes).unwrap()),
            }
        }

        fn bytes<const N: usize>(&mut self) -> [u8; N] {
            let mut bytes = [0; N];
            self.socket.read_exact(&mut bytes).unwrap();
            bytes
        }

        /// Comes in with a password. Returns the number with which it was sent away, if so.
        pub fn enter(port: u16, password: &str, packed: bool, takes: Option<u32>) -> Result<Self, u64> {
            let lines = format!("Host: 127.0.0.1:{port}\r\n{}", if packed { "Sec-WebSocket-Protocol: obswebsocket.msgpack\r\n" } else { "" });
            let mut this = Self::knock(port, &lines).unwrap();
            assert_eq!(this.packed, packed);
            let hello = this.hear().unwrap();
            let (salt, riddle) = (hello["d"]["authentication"]["salt"].as_str().unwrap(), hello["d"]["authentication"]["challenge"].as_str().unwrap());
            let secret = base64(&sha256(format!("{password}{salt}").as_bytes()));
            let mut who = json!({ "rpcVersion": 1, "authentication": base64(&sha256(format!("{secret}{riddle}").as_bytes())) });
            if let Some(takes) = takes {
                who["eventSubscriptions"] = takes.into();
            }
            this.say(1, &who);
            let answer = this.hear().unwrap();
            if answer["op"] == 2 { Ok(this) } else { Err(answer["d"].as_u64().unwrap()) }
        }

        pub fn ask(&mut self, kind: &str, data: Value) -> String {
            self.next += 1;
            let id = self.next.to_string();
            self.say(6, &json!({ "requestType": kind, "requestId": id, "requestData": data }));
            id
        }

        /// Waits for the answer with this number, and keeps the events that come before it.
        pub fn answer(&mut self, id: &str) -> Value {
            loop {
                let mut message = self.hear().expect("an answer");
                match message["op"].as_u64() {
                    Some(5) => self.events.push(message["d"].take()),
                    Some(7 | 9) if message["d"]["requestId"] == id => return message["d"].take(),
                    _ => panic!("{message}"),
                }
            }
        }
    }

    fn server() -> Server {
        Server::start(0, "a good password", Arc::new(|| ())).unwrap()
    }

    /// Answers what is asked for as long as `work` goes on.
    fn answering<T: Send>(server: &Server, work: impl FnOnce(u16) -> T + Send) -> T {
        let port = server.port();
        thread::scope(|s| {
            let work = s.spawn(move || work(port));
            while !work.is_finished() {
                while let Some(ask) = server.asked() {
                    let with = match ask.kind.as_str() {
                        "Double" => Ok(Reply::Now(json!({ "is": ask.data["n"].as_i64().unwrap() * 2 }))),
                        "Slow" => Ok(Reply::Later(Box::new(|| Ok(Value::Null)))),
                        _ => Err((code::UNKNOWN, "No.".into())),
                    };
                    ask.answer(with);
                }
                thread::sleep(Duration::from_millis(2));
            }
            work.join().unwrap()
        })
    }

    #[test]
    fn a_program_with_the_password_is_heard() {
        let server = server();
        for packed in [false, true] {
            answering(&server, |port| {
                let mut deck = Deck::enter(port, "a good password", packed, None).unwrap();
                let id = deck.ask("Double", json!({ "n": 21 }));
                assert_eq!(deck.answer(&id), json!({ "requestType": "Double", "requestId": id, "requestStatus": { "result": true, "code": 100 }, "responseData": { "is": 42 } }));
                let id = deck.ask("Slow", Value::Null);
                assert_eq!(deck.answer(&id)["requestStatus"]["code"], 100);
                let id = deck.ask("Nonsense", Value::Null);
                assert_eq!(deck.answer(&id)["requestStatus"], json!({ "result": false, "code": 204, "comment": "No." }));
                // Several at once, until one fails.
                let one = |n: i32| json!({ "requestType": "Double", "requestData": { "n": n } });
                deck.say(8, &json!({ "requestId": "all", "haltOnFailure": true, "requests": [one(1), { "requestType": "Sleep", "requestData": { "sleepMillis": 5 } }, one(2), { "requestType": "Bad" }, one(3)] }));
                let all = deck.answer("all");
                assert_eq!(all["results"].as_array().unwrap().len(), 4, "{all}");
                assert_eq!(all["results"][2]["responseData"]["is"], 4);
            });
        }
    }

    #[test]
    fn events_go_to_those_who_take_them() {
        let server = server();
        let port = server.port();
        let mut all = Deck::enter(port, "a good password", false, None).unwrap();
        let mut some = Deck::enter(port, "a good password", true, Some(group::SCENES)).unwrap();
        assert_eq!(server.count(), 2);
        server.tell("InputMuteStateChanged", group::INPUTS, &json!({ "inputMuted": true }));
        server.tell("CurrentProgramSceneChanged", group::SCENES, &json!({ "sceneName": "A" }));
        assert_eq!(all.hear().unwrap()["d"]["eventType"], "InputMuteStateChanged");
        assert_eq!(some.hear().unwrap(), json!({ "op": 5, "d": { "eventType": "CurrentProgramSceneChanged", "eventIntent": 4, "eventData": { "sceneName": "A" } } }));
        // It changes its mind.
        some.say(3, &json!({ "eventSubscriptions": group::INPUTS }));
        assert_eq!(some.hear().unwrap()["op"], 2);
        server.tell("InputMuteStateChanged", group::INPUTS, &json!({}));
        assert_eq!(some.hear().unwrap()["d"]["eventType"], "InputMuteStateChanged");
        // Once it is turned off, nobody is left, and its port is free.
        drop(server);
        while let Some(message) = all.hear() {
            assert_ne!(message["op"], 2);
        }
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
    }

    /// One that somebody else wrote. Needs Node.
    #[test]
    #[ignore]
    fn the_client_of_node_understands_it() {
        const SCRIPT: &str = r#"
            const { createHash } = require("node:crypto");
            const hash = (text) => createHash("sha256").update(text).digest("base64");
            const socket = new WebSocket("ws://127.0.0.1:" + process.argv[1], "obswebsocket.json");
            const say = (op, d) => socket.send(JSON.stringify({ op, d }));
            socket.onmessage = ({ data }) => {
                const { op, d } = JSON.parse(data);
                if (op === 0) say(1, { rpcVersion: 1, authentication: hash(hash("a good password" + d.authentication.salt) + d.authentication.challenge) });
                if (op === 2) say(6, { requestType: "Double", requestId: "x", requestData: { n: 21, long: "ä".repeat(70000) } });
                if (op === 7) { console.log(socket.protocol, d.responseData.is); socket.close(); }
            };
            socket.onclose = ({ code, wasClean }) => console.log(code, wasClean);
        "#;
        let server = server();
        let out = answering(&server, |port| std::process::Command::new("node").args(["-e", SCRIPT, &port.to_string()]).output().unwrap());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "obswebsocket.json 42\n1000 true\n", "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn nobody_else_gets_in() {
        let server = server();
        let port = server.port();
        let begun = Instant::now();
        assert_eq!(Deck::enter(port, "a bad password", false, None).err(), Some(4009));
        assert!(begun.elapsed() > Duration::from_secs(1), "nobody can try many");
        let here = format!("Host: localhost:{port}\r\n");
        // Pages, and names that somebody else gave to this address.
        for lines in ["Host: evil.example\r\n".into(), String::new(), format!("{here}Origin: https://evil.example\r\n"), format!("{here}Origin: null\r\n"), format!("{here}Origin: http://localhost.evil.example\r\n"), format!("{here}Origin: http://127.0.0.1.evil.example:80\r\n")] {
            assert!(Deck::knock(port, &lines).is_none(), "{lines}");
        }
        for lines in [format!("{here}Origin: http://localhost:3000\r\n"), format!("{here}Origin: file://\r\n"), here.clone()] {
            assert!(Deck::knock(port, &lines).is_some(), "{lines}");
        }
        // Who does not say who it is gets nothing.
        for (message, end) in [(json!({ "op": 6, "d": { "requestType": "StartStream", "requestId": "1" } }), 4007), (json!({ "op": 1, "d": { "rpcVersion": 2 } }), 4010), (json!({ "op": 1, "d": { "rpcVersion": 1 } }), 4009), (json!([]), 4003)] {
            let mut deck = Deck::knock(port, &here).unwrap();
            deck.hear().unwrap();
            let bytes = message.to_string().into_bytes();
            deck.socket.write_all(&mask(frame(TEXT, &bytes), bytes.len())).unwrap();
            assert_eq!(deck.hear().unwrap()["d"], end, "{message}");
            assert!(deck.hear().is_none());
        }
        assert!(server.asked().is_none(), "nothing of it has come through");
        assert_eq!(server.count(), 0);
        // The port is only open to this computer.
        let mine = server.shared.port;
        assert_eq!(TcpListener::bind((Ipv4Addr::LOCALHOST, mine)).err().map(|e| e.kind()), Some(ErrorKind::AddrInUse));
        assert!(Server::start(mine, "x", Arc::new(|| ())).err().unwrap().contains("another program uses the port"));
    }
}
