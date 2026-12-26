//! RTMP, to the point of publishing a stream. The connection is anything that reads and writes; it does
//! not block: a read that has nothing yet says so with `WouldBlock`.

use std::collections::HashMap;
use std::io::{self, ErrorKind, Read, Write};
use std::time::{Duration, Instant};

use crate::Codec;
use crate::codec::Carried;
use crate::amf::{self, Value};

/// How large the pieces are that messages are sent in.
const CHUNK: usize = 4096;
/// The longest message a server may send. They are short; anything else is not RTMP.
const LONGEST: usize = 1 << 20;

/// Where to stream to, from an address such as `rtmps://live.example/app`.
#[derive(Clone, PartialEq, Debug)]
pub struct Address {
    pub encrypted: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
}

impl Address {
    pub fn parse(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let after = |scheme: &str| url.get(..scheme.len()).filter(|s| s.eq_ignore_ascii_case(scheme)).map(|_| &url[scheme.len()..]);
        let (encrypted, rest) = after("rtmps://").map(|rest| (true, rest)).or(after("rtmp://").map(|rest| (false, rest)))?;
        let (server, app) = rest.split_once('/')?;
        // A colon can also be within an IPv6 address, which is in brackets.
        let colon = server.rfind(':').filter(|at| !server[*at..].contains(']'));
        let port = colon.map_or(Some(usual_port(encrypted)), |at| server[at + 1..].parse().ok())?;
        let host = &server[..colon.unwrap_or(server.len())];
        if host.is_empty() || app.is_empty() {
            return None;
        }
        Some(Self { encrypted, host: host.into(), port, app: app.into() })
    }

    /// It is this computer itself: nobody else sees what is sent there.
    pub fn is_here(&self) -> bool {
        let host = self.host.trim_start_matches('[').trim_end_matches(']');
        host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }

    fn url(&self) -> String {
        let mut url = String::from(if self.encrypted { "rtmps://" } else { "rtmp://" });
        url += &self.host;
        if self.port != usual_port(self.encrypted) {
            url += &format!(":{}", self.port);
        }
        url + "/" + &self.app
    }
}

fn usual_port(encrypted: bool) -> u16 {
    if encrypted { 443 } else { 1935 }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Audio = 8,
    Video = 9,
    Data = 18,
}

struct Message {
    kind: u8,
    body: Vec<u8>,
}

/// What has come of a message on one of the chunk streams.
#[derive(Default)]
struct Coming {
    kind: u8,
    long: usize,
    body: Vec<u8>,
    /// Its time did not fit the short field: four more bytes are in each chunk.
    extended: bool,
}

pub struct Publisher<S> {
    stream: S,
    unread: Vec<u8>,
    coming: HashMap<u32, Coming>,
    /// How large the server's chunks are.
    their_chunk: usize,
    /// The server wants to know what came every so many bytes.
    window: u32,
    received: u32,
    told: u32,
}

fn odd(what: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what.to_owned())
}

impl<S: Read + Write> Publisher<S> {
    /// Connects to the app and starts to publish pictures in `codec` as `key`. `patience`: for all of it.
    pub fn open(stream: S, to: &Address, key: &str, codec: Codec, patience: Duration) -> io::Result<Self> {
        let until = Instant::now() + patience;
        let mut this = Self { stream, unread: Vec::new(), coming: HashMap::new(), their_chunk: 128, window: 0, received: 0, told: 0 };
        this.shake_hands(until)?;
        this.message(2, 1, 0, 0, &(CHUNK as u32).to_be_bytes())?;
        let mut app = vec![
            ("app".into(), Value::text(&to.app)),
            ("type".into(), Value::text("nonprivate")),
            ("flashVer".into(), Value::text(concat!("FMLE/3.0 (compatible; Umbercast/", env!("CARGO_PKG_VERSION"), ")"))),
            ("tcUrl".into(), Value::text(to.url())),
        ];
        if let Some(Carried::New(name)) = codec.carried() {
            // Nobody has to be asked for the old ones, and an old server need not hear of any other.
            app.push(("fourCcList".into(), Value::List(vec![Value::text(String::from_utf8_lossy(name))])));
        }
        this.command(0, &[Value::text("connect"), Value::Number(1.0), Value::Object(app)])?;
        this.answer(1.0, until)?;
        // The first two are what Adobe's own encoder says; some servers wait for them.
        this.command(0, &[Value::text("releaseStream"), Value::Number(2.0), Value::Null, Value::text(key)])?;
        this.command(0, &[Value::text("FCPublish"), Value::Number(3.0), Value::Null, Value::text(key)])?;
        this.command(0, &[Value::text("createStream"), Value::Number(4.0), Value::Null])?;
        this.answer(4.0, until)?;
        this.command(1, &[Value::text("publish"), Value::Number(5.0), Value::Null, Value::text(key), Value::text("live")])?;
        loop {
            let message = this.wait(until)?;
            let values = amf::read_all(&message.body);
            if message.kind == 20 && values.first() == Some(&Value::text("onStatus")) {
                let info = values.get(3).cloned().unwrap_or(Value::Null);
                return match info.get("code") {
                    Some("NetStream.Publish.Start") => Ok(this),
                    code => Err(io::Error::new(ErrorKind::PermissionDenied, info.get("description").or(code).unwrap_or("refused").to_owned())),
                };
            }
        }
    }

    fn shake_hands(&mut self, until: Instant) -> io::Result<()> {
        let mut hello = vec![3, 0, 0, 0, 0, 0, 0, 0, 0];
        // Any bytes will do, as long as the server gives them back.
        hello.extend((0..1528u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8));
        self.stream.write_all(&hello)?;
        while self.unread.len() < 1 + 1536 {
            self.read_more(until)?;
        }
        if self.unread[0] != 3 {
            return Err(odd("this server does not speak RTMP"));
        }
        let theirs: Vec<u8> = self.unread.drain(..1537).skip(1).collect();
        self.stream.write_all(&theirs)?;
        while self.unread.len() < 1536 {
            self.read_more(until)?;
        }
        self.unread.drain(..1536);
        Ok(())
    }

    fn command(&mut self, stream: u32, values: &[Value]) -> io::Result<()> {
        self.message(3, 20, 0, stream, &amf::write_all(values))
    }

    /// Waits for what the server says to the command with this number.
    fn answer(&mut self, number: f64, until: Instant) -> io::Result<()> {
        loop {
            let message = self.wait(until)?;
            let values = amf::read_all(&message.body);
            if message.kind != 20 || values.get(1) != Some(&Value::Number(number)) {
                continue;
            }
            return match &values[0] {
                Value::Text(name) if name == "_result" => Ok(()),
                _ => Err(io::Error::new(ErrorKind::PermissionDenied, values.iter().find_map(|v| v.get("description")).unwrap_or("refused").to_owned())),
            };
        }
    }

    fn wait(&mut self, until: Instant) -> io::Result<Message> {
        loop {
            if let Some(message) = self.next_message()? {
                return Ok(message);
            }
            self.read_more(until)?;
        }
    }

    /// Reads at least a byte.
    fn read_more(&mut self, until: Instant) -> io::Result<()> {
        loop {
            // Also if there is always more: it may never be the answer.
            if Instant::now() > until {
                return Err(io::Error::new(ErrorKind::TimedOut, "the server does not answer"));
            }
            if self.read_now()? {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Reads what is there. Returns whether there was anything.
    fn read_now(&mut self) -> io::Result<bool> {
        let mut buffer = [0; 4096];
        match self.stream.read(&mut buffer) {
            Ok(0) => Err(io::Error::new(ErrorKind::ConnectionAborted, "the server hung up")),
            Ok(count) => {
                self.unread.extend(&buffer[..count]);
                self.received = self.received.wrapping_add(count as u32);
                Ok(true)
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Sends one message: `on` is the chunk stream, `stream` the published one (or 0).
    fn message(&mut self, on: u8, kind: u8, time: u32, stream: u32, body: &[u8]) -> io::Result<()> {
        let mut out = Vec::with_capacity(body.len() + body.len() / CHUNK * 5 + 16);
        let short = time.min(0xFF_FFFF);
        out.push(on);
        out.extend(&short.to_be_bytes()[1..]);
        out.extend(&(body.len() as u32).to_be_bytes()[1..]);
        out.push(kind);
        out.extend(stream.to_le_bytes());
        for (n, piece) in body.chunks(CHUNK).enumerate() {
            if n > 0 {
                out.push(0xC0 | on);
            }
            if short == 0xFF_FFFF {
                out.extend(time.to_be_bytes());
            }
            out.extend(piece);
        }
        self.stream.write_all(&out)
    }

    /// A message that is whole, if there is one. What concerns only the connection is dealt with here.
    fn next_message(&mut self) -> io::Result<Option<Message>> {
        while let Some(message) = self.next_chunk()? {
            let number = message.body.get(..4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
            match (message.kind, number) {
                (1, Some(size)) => self.their_chunk = (size as usize & 0x7FFF_FFFF).clamp(1, LONGEST),
                (5, Some(size)) => self.window = size,
                // Pinged: says the same back.
                (4, _) if message.body.len() >= 6 && message.body[..2] == [0, 6] => {
                    let mut pong = message.body[..6].to_vec();
                    pong[1] = 7;
                    self.message(2, 4, 0, 0, &pong)?;
                }
                (1..=6, _) => {}
                _ => return Ok(Some(message)),
            }
        }
        if self.window > 0 && self.received.wrapping_sub(self.told) >= self.window / 2 {
            self.told = self.received;
            self.message(2, 3, 0, 0, &self.received.to_be_bytes())?;
        }
        Ok(None)
    }

    /// Takes the next chunk out of what was read, and returns the message it completes. Nothing if the
    /// chunk is not whole yet or completes none.
    fn next_chunk(&mut self) -> io::Result<Option<Message>> {
        loop {
            let data = &self.unread;
            let Some(&first) = data.first() else { return Ok(None) };
            let (on, mut at) = match (first & 63, data.get(1), data.get(2)) {
                (0, Some(a), _) => (64 + u32::from(*a), 2),
                (1, Some(a), Some(b)) => (64 + u32::from(*a) + 256 * u32::from(*b), 3),
                (0 | 1, ..) => return Ok(None),
                (on, ..) => (u32::from(on), 1),
            };
            let fields = [11, 7, 3, 0][usize::from(first >> 6)];
            let Some(head) = data.get(at..at + fields) else { return Ok(None) };
            at += fields;
            if self.coming.len() > 64 {
                return Err(odd("too many chunk streams"));
            }
            let known = self.coming.entry(on).or_default();
            // Not kept until the whole chunk is there: it is read again then.
            let (mut kind, mut long, mut extended) = (known.kind, known.long, known.extended);
            if fields >= 3 {
                extended = head[..3] == [0xFF; 3];
            }
            if fields >= 7 {
                long = usize::from(head[3]) << 16 | usize::from(head[4]) << 8 | usize::from(head[5]);
                kind = head[6];
            }
            if long > LONGEST {
                return Err(odd("a message that is too long"));
            }
            at += if extended { 4 } else { 0 };
            let piece = (long - known.body.len().min(long)).min(self.their_chunk);
            let Some(body) = data.get(at..at + piece) else { return Ok(None) };
            known.body.extend(body);
            (known.kind, known.long, known.extended) = (kind, long, extended);
            let whole = (known.body.len() >= long).then(|| Message { kind, body: std::mem::take(&mut known.body) });
            self.unread.drain(..at + piece);
            if whole.is_some() {
                return Ok(whole);
            }
        }
    }

    /// Sends sound, a picture or a description; `time` in milliseconds.
    pub fn send(&mut self, kind: Kind, time: u32, body: &[u8]) -> io::Result<()> {
        let on = if kind == Kind::Audio { 4 } else { 6 };
        self.message(on, kind as u8, time, 1, body)
    }

    /// Hears what the server has to say meanwhile, a little at a time. An error is the end of the stream, and says why.
    pub fn listen(&mut self) -> io::Result<()> {
        if self.read_now()? {
            while let Some(message) = self.next_message()? {
                let values = amf::read_all(&message.body);
                let info = values.get(3).unwrap_or(&Value::Null);
                if message.kind == 20 && info.get("level") == Some("error") {
                    return Err(io::Error::new(ErrorKind::ConnectionAborted, info.get("description").or(info.get("code")).unwrap_or("refused").to_owned()));
                }
            }
        }
        Ok(())
    }

    /// Says that the stream is over, so that the platform does not wait for more.
    pub fn close(mut self, key: &str) -> io::Result<()> {
        self.command(0, &[Value::text("FCUnpublish"), Value::Number(6.0), Value::Null, Value::text(key)])?;
        self.command(0, &[Value::text("deleteStream"), Value::Number(7.0), Value::Null, Value::Number(1.0)])?;
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn addresses_are_understood() {
        let twitch = Address::parse("rtmps://live.twitch.tv/app/").unwrap();
        assert_eq!(twitch, Address { encrypted: true, host: "live.twitch.tv".into(), port: 443, app: "app".into() });
        assert_eq!(twitch.url(), "rtmps://live.twitch.tv/app");
        let own = Address::parse("rtmp://127.0.0.1:1940/live/inner").unwrap();
        assert_eq!((own.port, own.app.as_str(), own.url().as_str()), (1940, "live/inner", "rtmp://127.0.0.1:1940/live/inner"));
        for bad in ["http://a/b", "rtmp://a", "rtmp:///app", "a/b", "rtmp://a:x/b"] {
            assert_eq!(Address::parse(bad), None, "{bad}");
        }
    }

    /// A server that takes the stream of whoever knows the key, with small chunks and a ping, as they do.
    /// It is a `Publisher` itself, seen from the other side.
    fn server(tell: mpsc::Sender<(u8, Vec<u8>)>) -> Address {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut hello = [0; 1537];
            stream.read_exact(&mut hello).unwrap();
            stream.write_all(&hello).unwrap();
            stream.write_all(&hello[1..]).unwrap();
            stream.read_exact(&mut hello[1..]).unwrap();
            let mut me = Publisher { stream, unread: Vec::new(), coming: HashMap::new(), their_chunk: 128, window: 0, received: 0, told: 0 };
            let until = Instant::now() + Duration::from_secs(10);
            me.message(2, 5, 0, 0, &5000u32.to_be_bytes()).unwrap();
            me.message(2, 1, 0, 0, &(CHUNK as u32).to_be_bytes()).unwrap();
            while let Ok(message) = me.wait(until) {
                let values = amf::read_all(&message.body);
                match values.first() {
                    Some(Value::Text(name)) if name == "connect" || name == "createStream" => {
                        me.command(0, &[Value::text("_result"), values[1].clone(), Value::Null, Value::Number(1.0)]).unwrap();
                    }
                    Some(Value::Text(name)) if name == "publish" => {
                        me.message(2, 4, 0, 0, &[0, 6, 1, 2, 3, 4]).unwrap();
                        let good = values[3] == Value::text("secret");
                        let (code, level) = if good { ("NetStream.Publish.Start", "status") } else { ("NetStream.Publish.BadName", "error") };
                        let pad = ("pad".to_owned(), Value::text("x".repeat(9000)));
                        let info = vec![("level".into(), Value::text(level)), ("code".into(), Value::text(code)), pad, ("description".into(), Value::text("wrong key"))];
                        me.command(1, &[Value::text("onStatus"), Value::Number(0.0), Value::Null, Value::Object(info)]).unwrap();
                    }
                    _ => _ = tell.send((message.kind, message.body)),
                }
            }
        });
        Address { encrypted: false, host: "127.0.0.1".into(), port, app: "live".into() }
    }

    fn connect(to: &Address, key: &str) -> io::Result<Publisher<TcpStream>> {
        let stream = TcpStream::connect((to.host.as_str(), to.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        Publisher::open(stream, to, key, Codec::H264, Duration::from_secs(10))
    }

    #[test]
    fn a_stream_arrives_whole() {
        let (tell, told) = mpsc::channel();
        let to = server(tell);
        let mut publisher = connect(&to, "secret").unwrap();
        // Longer than a chunk, and late enough for the long form of the time.
        let picture: Vec<u8> = (0..20_000u32).map(|n| n as u8).collect();
        publisher.send(Kind::Video, 0x0100_0000, &picture).unwrap();
        publisher.send(Kind::Audio, 0x0100_0010, &[1, 2, 3]).unwrap();
        publisher.listen().unwrap();
        publisher.close("secret").unwrap();
        let messages: Vec<(u8, Vec<u8>)> = std::iter::from_fn(|| told.recv_timeout(Duration::from_secs(5)).ok()).collect();
        assert!(messages.contains(&(9, picture)) && messages.contains(&(8, vec![1, 2, 3])));
        assert!(messages.iter().any(|(_, body)| amf::read_all(body).first() == Some(&Value::text("deleteStream"))));
    }

    #[test]
    fn a_wrong_key_says_why() {
        let to = server(mpsc::channel().0);
        let e = connect(&to, "guess").err().unwrap();
        assert_eq!((e.kind(), e.to_string().as_str()), (ErrorKind::PermissionDenied, "wrong key"));
    }

    #[test]
    fn a_server_that_never_stops_does_not_hold_anyone() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = Address { encrypted: false, host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), app: "live".into() };
        thread::spawn(move || {
            for client in listener.incoming() {
                let mut client = client.unwrap();
                let mut hello = vec![0; 1537];
                client.read_exact(&mut hello).unwrap();
                hello.extend_from_within(1..);
                // A greeting, and then nothing but how much it wants to be told.
                let endless = [2, 0, 0, 0, 0, 0, 4, 5, 0, 0, 0, 0, 0x7F, 0, 0, 0].repeat(4000);
                thread::spawn(move || {
                    _ = client.write_all(&hello);
                    while client.write_all(&endless).is_ok() {}
                });
            }
        });
        let connected = || {
            let stream = TcpStream::connect((to.host.as_str(), to.port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
            stream
        };
        let begun = Instant::now();
        let e = Publisher::open(connected(), &to, "k", Codec::H264, Duration::from_millis(300)).err().unwrap();
        assert_eq!(e.kind(), ErrorKind::TimedOut);
        let mut live = Publisher { stream: connected(), unread: Vec::new(), coming: HashMap::new(), their_chunk: 128, window: 0, received: 0, told: 0 };
        live.shake_hands(Instant::now() + Duration::from_secs(2)).unwrap();
        live.listen().unwrap();
        assert!(begun.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_server_that_says_nothing_or_nonsense_is_given_up() {
        for (says, kind) in [(None, ErrorKind::TimedOut), (Some([b'H'; 4000]), ErrorKind::InvalidData)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let to = Address { encrypted: false, host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), app: "live".into() };
            let stream = TcpStream::connect((to.host.as_str(), to.port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
            let (mut server, _) = listener.accept().unwrap();
            says.iter().for_each(|says| server.write_all(says).unwrap());
            let e = Publisher::open(stream, &to, "k", Codec::H264, Duration::from_millis(300)).err().unwrap();
            assert_eq!(e.kind(), kind);
        }
    }
}
