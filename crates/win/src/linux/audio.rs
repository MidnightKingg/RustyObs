//! Sound devices and programs that play, through the sound server: PipeWire's or PulseAudio, which speak the same.
//! Each source has a connection of its own, and what it asked for ends with that.

use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{fs, thread};

use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::*;
use umbercast_core::RATE;
use umbercast_core::mix::{Frame, Line, add};
use umbercast_core::project::Source;

use super::desk::{self, parent, program};
use crate::clock;
use crate::sound::{Device, FILLED, Kind, Playing};

/// What comes from the server besides answers.
enum Came {
    /// Of a stream, and the position at which it came.
    Sound(u32, i64, Vec<Frame>),
    /// So many bytes should be played next.
    Room(usize),
    /// A device, or a program that plays, is there or gone or another.
    News,
    /// A stream has ended.
    Gone(u32),
}

struct Server {
    socket: BufReader<UnixStream>,
    version: u16,
    /// The number of the last question.
    asked: u32,
    /// What came while an answer was waited for.
    came: VecDeque<Came>,
}

/// How long nothing may come before it is looked whether to go on, and how long an answer may take.
const BEAT: Duration = Duration::from_millis(100);
const PATIENCE: Duration = Duration::from_secs(5);
const FRAME: usize = size_of::<Frame>();
/// How much comes at once.
const PIECE: u32 = RATE / 100;
const SPEC: SampleSpec = SampleSpec { format: SampleFormat::Float32Le, channels: 2, sample_rate: RATE };

fn said(e: impl std::fmt::Display) -> String {
    format!("The sound server does not answer: {e}")
}

fn waits(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

fn text(name: Option<&CStr>) -> String {
    name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn name(name: &str) -> Option<CString> {
    CString::new(name).ok()
}

impl Server {
    fn open() -> Result<Self, String> {
        let place = pulseaudio::socket_path_from_env().ok_or("There is no sound server, neither PipeWire nor PulseAudio.")?;
        let socket = UnixStream::connect(place).map_err(said)?;
        socket.set_read_timeout(Some(BEAT)).map_err(said)?;
        let mut this = Self { socket: BufReader::new(socket), version: MAX_VERSION, asked: 0, came: VecDeque::new() };
        // PipeWire makes none and takes any, but it has to be as long as one.
        let cookie = pulseaudio::cookie_path_from_env().and_then(|p| fs::read(p).ok()).unwrap_or_else(|| vec![0; 256]);
        let known: AuthReply = this.ask(&Command::Auth(AuthParams { version: MAX_VERSION, supports_shm: false, supports_memfd: false, cookie }))?;
        this.version = known.version.min(MAX_VERSION);
        let mut about = Props::new();
        about.set(Prop::ApplicationName, c"Umbercast");
        about.set(Prop::ApplicationProcessId, name(&std::process::id().to_string()).unwrap_or_default());
        _ = this.ask::<SetClientNameReply>(&Command::SetClientName(about))?;
        Ok(this)
    }

    fn fill(&mut self, all: &mut [u8]) -> Result<(), String> {
        let (until, mut done) = (Instant::now() + PATIENCE, 0);
        while done < all.len() {
            match self.socket.read(&mut all[done..]) {
                Ok(0) => return Err(said("it has ended")),
                Ok(count) => done += count,
                Err(e) if waits(&e) && Instant::now() < until => {}
                Err(e) => return Err(said(e)),
            }
        }
        Ok(())
    }

    /// The next message, and which stream it is for. Nothing if none comes for a moment.
    fn message(&mut self) -> Result<Option<(u32, Vec<u8>)>, String> {
        match self.socket.fill_buf() {
            Ok([]) => return Err(said("it has ended")),
            Ok(_) => {}
            Err(e) if waits(&e) => return Ok(None),
            Err(e) => return Err(said(e)),
        }
        let mut head = [0; DESCRIPTOR_SIZE];
        self.fill(&mut head)?;
        let head = read_descriptor(&mut &head[..]).map_err(said)?;
        if head.length as usize > MAX_MEMBLOCKQ_LENGTH {
            return Err(said("a message is too long"));
        }
        let mut body = vec![0; head.length as usize];
        self.fill(&mut body)?;
        Ok(Some((head.channel, body)))
    }

    /// Keeps what a message says, unless it is the answer to the last question: that is returned.
    fn sort(&mut self, stream: u32, body: Vec<u8>) -> Result<Option<Vec<u8>>, String> {
        if stream != u32::MAX {
            let frames: Vec<Frame> = body.as_chunks::<4>().0.as_chunks::<2>().0.iter().map(|side| side.map(f32::from_le_bytes)).collect();
            let at = clock::sample(clock::now()) - frames.len() as i64;
            self.came.push_back(Came::Sound(stream, at, frames));
            return Ok(None);
        }
        let mut rest = &body[..];
        // There are some that nobody here asked for or knows.
        let Ok((number, command)) = Command::read_tag_prefixed(&mut rest, self.version) else { return Ok(None) };
        self.came.push_back(match command {
            Command::Reply if number == self.asked => return Ok(Some(rest.to_vec())),
            Command::Error(PulseError::NoEntity) if number == self.asked => return Err("This device is not there.".into()),
            Command::Error(e) if number == self.asked => return Err(said(format!("{e:?}"))),
            Command::Request(room) => Came::Room(room.length as usize),
            Command::SubscribeEvent(_) => Came::News,
            Command::RecordStreamKilled(stream) | Command::PlaybackStreamKilled(stream) => Came::Gone(stream),
            _ => return Ok(None),
        });
        Ok(None)
    }

    /// Asks something, and waits for the answer.
    fn tell(&mut self, what: &Command) -> Result<Vec<u8>, String> {
        self.asked += 1;
        write_command_message(self.socket.get_mut(), self.asked, what, self.version).map_err(said)?;
        let until = Instant::now() + PATIENCE;
        while Instant::now() < until {
            if let Some((stream, body)) = self.message()? && let Some(answer) = self.sort(stream, body)? {
                return Ok(answer);
            }
        }
        Err(said("it takes too long"))
    }

    fn ask<T: CommandReply>(&mut self, what: &Command) -> Result<T, String> {
        let answer = self.tell(what)?;
        TagStructReader::new(&mut &answer[..], self.version).read().map_err(said)
    }

    /// What comes next. Nothing if that takes longer than a moment.
    fn next(&mut self) -> Result<Option<Came>, String> {
        if self.came.is_empty() && let Some((stream, body)) = self.message()? {
            self.sort(stream, body)?;
        }
        Ok(self.came.pop_front())
    }

    fn devices(&mut self, kind: Kind) -> Result<Vec<Device>, String> {
        let one = |id: &CStr, name: Option<&CStr>| Device { id: text(Some(id)), name: text(name.or(Some(id))) };
        Ok(match kind {
            Kind::Desktop => self.ask::<SinkInfoList>(&Command::GetSinkInfoList)?.iter().map(|s| one(&s.name, s.description.as_deref())).collect(),
            // What a speaker plays is there as well, as if a microphone heard it.
            Kind::Microphone => self.ask::<SourceInfoList>(&Command::GetSourceInfoList)?.iter().filter(|s| s.monitor_of_sink_index.is_none()).map(|s| one(&s.name, s.description.as_deref())).collect(),
        })
    }

    /// The device that is wanted or, for nothing, the one that the desktop uses.
    fn find(&mut self, kind: Kind, wanted: &str) -> Result<String, String> {
        let usual = |known: ServerInfo| if kind == Kind::Desktop { known.default_sink_name } else { known.default_source_name };
        let id = if wanted.is_empty() { text(usual(self.ask(&Command::GetServerInfo)?).as_deref()) } else { wanted.to_owned() };
        let there = self.devices(kind)?.iter().any(|d| d.id == id);
        there.then_some(id).ok_or_else(|| if wanted.is_empty() { "There is no sound device." } else { "This sound device is not connected." }.into())
    }

    /// Listens to a device or, with `only`, to what one program plays.
    fn record(&mut self, device: Option<CString>, only: Option<u32>) -> Result<u32, String> {
        let wanted = RecordStreamParams {
            sample_spec: SPEC,
            channel_map: ChannelMap::stereo(),
            source_name: device,
            buffer_attr: BufferAttr { fragment_size: PIECE * FRAME as u32, ..Default::default() },
            flags: StreamFlags { adjust_latency: true, no_move: true, ..Default::default() },
            direct_on_input_index: only,
            cvolume: Some(ChannelVolume::norm(2)),
            props: about(),
            ..Default::default()
        };
        Ok(self.ask::<CreateRecordStreamReply>(&Command::CreateRecordStream(wanted))?.channel)
    }
}

fn about() -> Props {
    let mut about = Props::new();
    about.set(Prop::MediaName, c"Umbercast");
    about
}

pub fn devices(kind: Kind) -> Vec<Device> {
    Server::open().and_then(|mut s| s.devices(kind)).unwrap_or_default()
}

/// The programs whose sound can be heard: those with windows, and those that play something now.
pub fn programs() -> Vec<desk::Window> {
    let mut all = desk::windows();
    all.retain(|w| w.handle != desk::ASKED);
    for playing in Server::open().and_then(|mut s| s.ask::<SinkInputInfoList>(&Command::GetSinkInputInfoList)).unwrap_or_default() {
        let (Some(program), title) = (names(&playing).into_iter().next(), word(&playing, Prop::ApplicationName)) else { continue };
        if !all.iter().any(|w| w.program == program) {
            all.push(desk::Window { handle: 0, program, title: title.unwrap_or_default() });
        }
    }
    all
}

fn word(playing: &SinkInputInfo, what: Prop) -> Option<String> {
    let bytes = playing.props.get(what)?;
    Some(String::from_utf8_lossy(bytes).trim_end_matches('\0').to_owned()).filter(|w| !w.is_empty())
}

/// What the program that plays this is called, and those that began it.
fn names(playing: &SinkInputInfo) -> Vec<String> {
    let process = word(playing, Prop::ApplicationProcessId).and_then(|p| p.parse().ok());
    let above = std::iter::successors(process, |p| parent(*p)).take(16).filter_map(program);
    let itself = [word(playing, Prop::ApplicationProcessBinary), word(playing, Prop::ApplicationName)].into_iter().flatten();
    // Wine only runs the one that is meant.
    itself.chain(above).filter(|name| !name.starts_with("wine")).collect()
}

/// Returns when it should stop, or when there is another to listen to.
pub(crate) fn listen(source: &Source, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>, using: &Mutex<Option<String>>) -> Result<(), String> {
    match source {
        Source::Desktop { device } | Source::Microphone { device } => {
            let kind = if let Source::Desktop { .. } = source { Kind::Desktop } else { Kind::Microphone };
            let wanted = device.as_deref().unwrap_or_default();
            let mut server = Server::open()?;
            server.tell(&Command::Subscribe(SubscriptionMask::SERVER))?;
            let mine = server.find(kind, wanted)?;
            let from = if kind == Kind::Desktop { server.ask::<SinkInfoList>(&Command::GetSinkInfoList)?.into_iter().find(|s| text(Some(&s.name)) == mine).and_then(|s| s.monitor_source_name) } else { name(&mine) };
            let stream = server.record(Some(from.ok_or("This sound device cannot be recorded.")?), None)?;
            *using.lock().unwrap() = Some(mine.clone());
            *trouble.lock().unwrap() = None;
            // How long a microphone's sound is on its way.
            let mut late = None;
            while !stop.load(Ordering::Relaxed) {
                match server.next()? {
                    Some(Came::Sound(_, at, frames)) => {
                        if late.is_none() && kind == Kind::Microphone {
                            let known: RecordLatency = server.ask(&Command::GetRecordLatency(LatencyParams { channel: stream, now: std::time::SystemTime::now() }))?;
                            late = Some((known.source_usec.min(500_000) * u64::from(RATE) / 1_000_000) as i64);
                        }
                        hear(&frames, at - late.unwrap_or(0));
                    }
                    Some(Came::News) if wanted.is_empty() && server.find(kind, "")? != mine => break,
                    Some(Came::Gone(_)) => break,
                    _ => {}
                }
            }
            Ok(())
        }
        Source::Program { program, .. } if program.is_empty() => Err("No program is chosen yet.".into()),
        Source::Program { program, .. } => hear_program(program, stop, hear, trouble),
        _ => {
            thread::sleep(Duration::from_secs(1));
            Ok(())
        }
    }
}

/// How long the parts of a program's sound are waited for, before they are put together.
const TOGETHER: i64 = RATE as i64 * 30 / 1000;

/// A program can play several things at once, each on its own.
fn hear_program(wanted: &str, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>) -> Result<(), String> {
    let mut server = Server::open()?;
    server.tell(&Command::Subscribe(SubscriptionMask::SINK_INPUT))?;
    // By the stream that hears it: what is heard, and what has come of it.
    let mut parts: HashMap<u32, (u32, Line)> = HashMap::new();
    let (mut look, mut done, mut block) = (true, clock::sample(clock::now()) - TOGETHER, Vec::new());
    while !stop.load(Ordering::Relaxed) {
        if std::mem::take(&mut look) {
            let all: SinkInputInfoList = server.ask(&Command::GetSinkInputInfoList)?;
            let all: Vec<u32> = all.iter().filter(|p| names(p).iter().any(|n| n.eq_ignore_ascii_case(wanted))).map(|p| p.index).collect();
            if all.is_empty() && !desk::windows().iter().any(|w| w.program.eq_ignore_ascii_case(wanted)) {
                return Err(format!("{wanted} is not running."));
            }
            let over: Vec<u32> = parts.iter().filter(|(_, (part, _))| !all.contains(part)).map(|(stream, _)| *stream).collect();
            for stream in over {
                parts.remove(&stream);
                _ = server.tell(&Command::DeleteRecordStream(stream));
            }
            for part in all {
                // One that has just ended is not there any more.
                if !parts.values().any(|(known, _)| *known == part) && let Ok(stream) = server.record(None, Some(part)) {
                    parts.insert(stream, (part, Line::default()));
                }
            }
            *trouble.lock().unwrap() = None;
        }
        match server.next()? {
            Some(Came::Sound(stream, at, frames)) => _ = parts.get_mut(&stream).map(|(_, line)| line.feed(&frames, at)),
            Some(Came::Gone(stream)) => _ = parts.remove(&stream),
            Some(Came::News) => look = true,
            _ => {}
        }
        let count = clock::sample(clock::now()) - TOGETHER - done;
        if count >= i64::from(PIECE) {
            // Whatever was longer ago than that, as while the computer slept, is over.
            let from = done.max(done + count - i64::from(RATE));
            let mut all = vec![[0.0; 2]; (done + count - from) as usize];
            for (_, line) in parts.values_mut() {
                block.clear();
                block.resize(all.len(), [0.0; 2]);
                line.take(from, &mut block);
                add(&mut all, &block);
            }
            if !parts.is_empty() {
                hear(&all, from);
            }
            done += count;
        }
    }
    Ok(())
}

/// Plays what is in the line of `now` until it should stop, or until there is another device to play on.
pub(crate) fn play(wanted: &str, stop: &AtomicBool, now: &Mutex<Playing>, trouble: &Mutex<Option<String>>) -> Result<(), String> {
    let mut server = Server::open()?;
    server.tell(&Command::Subscribe(SubscriptionMask::SERVER))?;
    let mine = server.find(Kind::Desktop, wanted)?;
    let bytes = FILLED * FRAME as u32;
    let params = PlaybackStreamParams {
        sample_spec: SPEC,
        channel_map: ChannelMap::stereo(),
        sink_name: name(&mine),
        buffer_attr: BufferAttr { target_length: bytes, minimum_request_length: PIECE * FRAME as u32 / 2, pre_buffering: 0, ..Default::default() },
        cvolume: Some(ChannelVolume::norm(2)),
        flags: StreamFlags { adjust_latency: true, no_move: true, ..Default::default() },
        props: about(),
        ..Default::default()
    };
    let made: CreatePlaybackStreamReply = server.ask(&Command::CreatePlaybackStream(params))?;
    server.came.push_back(Came::Room(made.requested_bytes as usize));
    *trouble.lock().unwrap() = None;
    let (mut given, mut out) = (0, Vec::<Frame>::new());
    while !stop.load(Ordering::Relaxed) {
        match server.next()? {
            Some(Came::Room(room)) => {
                out.clear();
                out.resize(room / FRAME, [0.0; 2]);
                {
                    let mut now = now.lock().unwrap();
                    // It asks as soon as so much of what it had is played.
                    now.played = (given + out.len() as i64 - i64::from(FILLED), clock::sample(clock::now()));
                    if now.device.is_none() {
                        now.device = Some(mine.clone());
                    }
                    now.line.take(given, &mut out);
                }
                write_memblock(server.socket.get_mut(), made.channel, bytemuck::cast_slice(&out), 0).map_err(said)?;
                given += out.len() as i64;
            }
            Some(Came::News) if wanted.is_empty() && server.find(Kind::Desktop, "")? != mine => break,
            Some(Came::Gone(_)) => break,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::{Command as Program, Stdio};
    use std::sync::Arc;

    use super::*;
    use crate::sound::{Listener, Player};

    /// How loud a tone is in this sound, from 0 to 1.
    fn loud(sound: &[Frame], tone: f64) -> f64 {
        let turn = |n: usize| (n as f64 * tone * std::f64::consts::TAU / f64::from(RATE)).sin_cos();
        let (sin, cos) = sound.iter().enumerate().fold((0.0, 0.0), |(s, c), (n, f)| (s + f64::from(f[0]) * turn(n).0, c + f64::from(f[0]) * turn(n).1));
        sin.hypot(cos) * 2.0 / sound.len() as f64
    }

    #[test]
    #[ignore = "plays tones: run it on a sound server of its own"]
    fn the_desktop_and_each_program_are_heard_apart() {
        let tone = |hertz: u32, to: &str| format!("-v error -re -f lavfi -i sine=f={hertz}:r=48000:d=20,volume=2 -ac 2 {to}");
        let run = |program: &str, args: &str, from: Stdio| Program::new(program).args(args.split(' ')).stdin(from).stdout(Stdio::piped()).spawn().unwrap();
        let mut one = run("ffmpeg", &tone(1000, "-f pulse one"), Stdio::null());
        // Two that are named the same are heard together.
        let mut half = run("ffmpeg", &tone(2000, "-f pulse half"), Stdio::null());
        let mut raw = run("ffmpeg", &tone(400, "-f f32le -"), Stdio::null());
        let mut other = run("pacat", "--playback --format=float32le --rate=48000 --channels=2 --latency-msec=100", raw.stdout.take().unwrap().into());
        let end = Instant::now() + Duration::from_secs(5);
        while !["ffmpeg", "pacat"].iter().all(|name| programs().iter().any(|p| p.program == *name)) {
            assert!(Instant::now() < end, "{:?}", programs().iter().map(|p| &p.program).collect::<Vec<_>>());
            thread::sleep(Duration::from_millis(20));
        }
        type Heard = Arc<Mutex<Vec<(i64, Vec<Frame>)>>>;
        let start = |source| {
            let heard = Heard::default();
            let to = heard.clone();
            (Listener::start(source, move |frames, at| to.lock().unwrap().push((at, frames.to_vec()))), heard)
        };
        let program = |name: &str| Source::Program { program: name.into(), title: String::new() };
        let all = [start(Source::Desktop { device: None }), start(program("ffmpeg")), start(program("pacat"))];
        // And what Umbercast plays itself.
        let player = Player::start(String::new());
        let begun = clock::sample(clock::now());
        let mut n = 0;
        while n < i64::from(RATE) * 3 {
            let block: Vec<Frame> = (n..n + 480).map(|n| [((n * 3000) as f64 * std::f64::consts::TAU / f64::from(RATE)).sin() as f32 * 0.2; 2]).collect();
            player.play(&block, begun + n);
            n += 480;
            thread::sleep(Duration::from_millis(((begun + n - clock::sample(clock::now())) * 1000 / i64::from(RATE)).max(0) as u64));
        }
        for (listener, _) in &all {
            assert_eq!(listener.trouble(), None);
        }
        let now = clock::sample(clock::now());
        for ((_, heard), (name, there)) in all.iter().zip([("desktop", [true; 4]), ("ffmpeg", [true, true, false, false]), ("pacat", [false, false, true, false])]) {
            let heard = heard.lock().unwrap();
            // Each piece has its time, and they follow each other without holes.
            let (at, last) = heard.last().unwrap();
            let late = now - at - last.len() as i64;
            assert!((0..4800).contains(&late), "{name} is {late} samples late");
            let sound: Vec<Frame> = heard.iter().flat_map(|(_, f)| f).copied().collect();
            let sound = &sound[sound.len() - RATE as usize..];
            for (tone, there) in [1000.0, 2000.0, 400.0, 3000.0].into_iter().zip(there) {
                let much = loud(sound, tone);
                assert!(if there { much > 0.1 } else { much < 0.01 }, "{name}: {tone} Hz is {much}");
                let holes = sound.chunks(480).filter(|part| there && loud(part, tone) < 0.05).count();
                assert_eq!(holes, 0, "{name}: {tone} Hz");
            }
        }
        // One that ends is not heard any more, and says so once none is left.
        for of in [&mut one, &mut half, &mut raw, &mut other] {
            _ = of.kill();
            _ = of.wait();
        }
        let end = Instant::now() + Duration::from_secs(5);
        while all[1].0.trouble().as_deref() != Some("ffmpeg is not running.") {
            assert!(Instant::now() < end, "{:?}", all[1].0.trouble());
            thread::sleep(Duration::from_millis(20));
        }
    }
}
