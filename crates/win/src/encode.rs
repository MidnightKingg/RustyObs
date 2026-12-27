//! Encoders: those that the system has, and those of FFmpeg.

use std::collections::VecDeque;
use std::io::{BufReader, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use umbercast_core::project::Size;
use umbercast_core::back::Back;
use umbercast_core::codec::{RECORDED, STREAMED, Tool, Wish, tools};
use umbercast_core::video::Unpacked;
use umbercast_core::{Codec, Effort, PICTURE_CLOCK, Packet, Quality, VideoFormat};

use crate::clock::SECOND;
use crate::compose::Nv12;
use crate::engine::{self, Engine, Found};
use crate::ffmpeg::{self, Ffmpeg, Run};
use crate::gpu::Gpu;
use crate::{Error, Result, say, wrong};

/// How many pictures may always wait for the encoder before one is left out.
const WAITING: usize = 6;
/// How much memory they may take, also while FFmpeg starts, which takes a moment and begins with the first picture.
const STARTING: usize = MEMORY / 4;
/// How long it may say nothing at the end.
pub(crate) const PATIENCE: Duration = Duration::from_secs(3);
/// How long FFmpeg may be busy without taking or giving anything. A slow encoder can need seconds for a group of pictures.
const HANGS: Duration = Duration::from_secs(if cfg!(test) { 6 } else { 30 });
/// How much memory pictures may take on their way to whoever encodes them elsewhere, if they are more than a few.
const MEMORY: usize = 1 << 30;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Settings {
    pub codec: Codec,
    /// The name of the encoder that is wanted; empty for the best one there is.
    pub by: String,
    pub size: Size,
    pub fps: u32,
    pub quality: Quality,
    /// Seconds from one key picture to the next. Platforms cut the stream there, and want 2.
    pub key: u32,
    pub effort: Effort,
    /// Goes before games while it works. Only on Windows.
    pub first: bool,
}

pub enum Out {
    /// Comes once, before the first packet.
    Format(VideoFormat),
    Packet(Packet),
    /// Nothing comes any more.
    Failed(String),
}

/// An encoder that this computer has.
#[derive(Clone, PartialEq, Debug)]
pub struct Maker {
    pub codec: Codec,
    /// What the system or FFmpeg calls it. It stays the same.
    pub name: String,
    pub hardware: bool,
    /// The entry of FFmpeg, if it is one of these.
    pub tool: Option<&'static Tool>,
}

impl Maker {
    /// As people know it.
    pub fn label(&self) -> String {
        let has = |part: &str| self.name.to_lowercase().contains(part);
        if let Some(tool) = self.tool {
            return if tool.label == "FFmpeg" { tool.label.to_owned() } else { format!("{} (FFmpeg)", tool.label) };
        }
        let by = if !self.hardware {
            "Software (Windows)"
        } else if has("nvidia") {
            "NVIDIA NVENC"
        } else if has("amd") {
            "AMD HW"
        } else if has("intel") {
            "Intel QuickSync"
        } else {
            &self.name
        };
        by.to_owned()
    }
}

/// What this computer can encode with.
#[derive(Clone, Default)]
pub struct Backend {
    /// All encoders there are, the best of each codec first.
    pub makers: Vec<Maker>,
    pub ffmpeg: Option<Arc<Ffmpeg>>,
}

impl Backend {
    /// Takes a moment.
    pub fn look() -> Self {
        let ffmpeg = engine::start().ok().and_then(|()| ffmpeg::get());
        Self { makers: makers(ffmpeg.as_ref()), ffmpeg }
    }

    pub fn has(&self, codec: Codec) -> bool {
        if codec == Codec::Raw { self.ffmpeg.is_some() } else { self.makers.iter().any(|m| m.codec == codec) }
    }
}

fn makers(ffmpeg: Option<&Arc<Ffmpeg>>) -> Vec<Maker> {
    let mut all = Vec::new();
    for codec in STREAMED.iter().map(|s| s.codec).chain(RECORDED.iter().map(|r| r.codec)) {
        for one in ways(codec, "", ffmpeg) {
            let (name, tool) = match &one {
                One::System(found) => (found.name(), None),
                One::Program(tool, _) => (tool.name.to_owned(), Some(*tool)),
                One::Memory => continue,
            };
            let new = Maker { codec, name, hardware: matches!(&one, One::System(found) if found.hardware()) || tool.is_some_and(|t| t.hardware), tool };
            // One for each display that a graphics card has, and codecs that are in both lists.
            if !all.contains(&new) {
                all.push(new);
            }
        }
    }
    all
}

/// One way to encode.
pub(crate) enum One {
    System(Found),
    Program(&'static Tool, Arc<Ffmpeg>),
    /// Not at all: the pictures are handed on as they are.
    Memory,
}

/// All ways to encode this, the best first. `by`: the name of the only one that is wanted, if it is there.
fn ways(codec: Codec, by: &str, ffmpeg: Option<&Arc<Ffmpeg>>) -> Vec<One> {
    if codec == Codec::Raw {
        return vec![One::Memory];
    }
    let (cards, others): (Vec<_>, Vec<_>) = engine::find(codec).into_iter().partition(Found::hardware);
    let programs = ffmpeg.into_iter().flat_map(|f| tools(codec).iter().filter(|t| f.has(t)).map(|t| One::Program(t, f.clone())));
    let mut all: Vec<One> = cards.into_iter().map(One::System).chain(programs).chain(others.into_iter().map(One::System)).collect();
    let named = |one: &One| match one {
        One::System(found) => found.name() == by,
        One::Program(tool, _) => tool.name == by,
        One::Memory => false,
    };
    // One that is gone, as after a change of the graphics card, is replaced by the best there is.
    if all.iter().any(named) {
        all.retain(named);
    }
    all
}

/// What an encoder has to do. Those of a graphics card also say here what they want and have.
#[cfg_attr(unix, expect(dead_code, reason = "only Windows' own say so"))]
pub(crate) enum Job {
    Picture(Arc<Nv12>, i64),
    Key,
    Rate(u32),
    Wants,
    Has,
    Drained,
    Failed(Error),
    End,
}

/// Encodes on a thread of its own. Dropped, it finishes what it was given.
pub struct Encoder {
    jobs: Sender<Job>,
    waiting: Arc<AtomicUsize>,
    /// How many may wait now.
    room: Arc<AtomicUsize>,
    worker: Option<JoinHandle<()>>,
    pub name: String,
    /// Whether it follows another rate while it works.
    pub follows: bool,
    #[cfg(windows)]
    _first: Option<crate::power::First>,
}

impl Encoder {
    pub fn start(gpu: &Gpu, settings: Settings, out: impl FnMut(Out) + Send + 'static) -> Result<Self> {
        engine::start()?;
        let ffmpeg = if tools(settings.codec).is_empty() || settings.codec == Codec::Raw { None } else { ffmpeg::get() };
        let ways = ways(settings.codec, &settings.by, ffmpeg.as_ref());
        Self::with(gpu, settings, ways, out)
    }

    /// With the first of `ways` that takes the job.
    fn with(gpu: &Gpu, settings: Settings, ways: Vec<One>, mut out: impl FnMut(Out) + Send + 'static) -> Result<Self> {
        // Before FFmpeg is started.
        #[cfg(windows)]
        let first = settings.first.then(crate::power::First::hold);
        let (jobs, mut todo) = channel();
        let more = if tools(settings.codec).is_empty() || ffmpeg::get().is_some() { "" } else { ". FFmpeg has one: see Settings, Advanced" };
        let mut last = wrong(format!("this computer has no encoder for {}{more}", settings.codec.name()));
        for one in ways {
            match Work::open(gpu, &one, &settings, &jobs) {
                Ok(mut work) => {
                    let name = match &one {
                        One::System(found) => found.name(),
                        One::Program(tool, _) => tool.name.to_owned(),
                        One::Memory => String::new(),
                    };
                    // Windows' own for H.265 takes no notice.
                    let follows = matches!(&one, One::System(found) if found.hardware() || settings.codec != Codec::Hevc);
                    let waiting = Arc::new(AtomicUsize::new(0));
                    let left = waiting.clone();
                    let room = Arc::new(AtomicUsize::new(if let One::Program(..) = &one { (settings.fps as usize).min(STARTING / long(settings.size).max(1)).max(WAITING) } else { reserve(settings.size, settings.fps) }));
                    let less = room.clone();
                    let worker = thread::spawn(move || {
                        engine::enter();
                        let mut telling = Telling { settings, told: false, out: &mut out };
                        let done = match &mut work {
                            Work::System(engine) => engine.run(&todo, &left, &mut telling).map_err(|e| say(&e)),
                            Work::Program(program) => program.run(&mut todo, (&left, &less), &mut telling),
                            Work::Memory(gpu) => in_memory(gpu, &todo, &left, &mut telling).map_err(|e| say(&e)),
                        };
                        if let Err(why) = done {
                            // From now on nobody takes pictures: all are left out.
                            less.store(0, Ordering::Release);
                            out(Out::Failed(why));
                        }
                    });
                    return Ok(Self { jobs, waiting, room, worker: Some(worker), name, follows, #[cfg(windows)] _first: first });
                }
                Err(e) => last = e,
            }
            // What the failed one had to say does not concern the next.
            while todo.try_recv().is_ok() {}
        }
        Err(last)
    }

    /// How many pictures may wait for it. More than usual while it starts.
    pub fn room(&self) -> usize {
        self.room.load(Ordering::Acquire)
    }

    /// Returns whether it is taken: the encoder may be too slow. `time`: in Windows' units from the start.
    pub fn give(&self, picture: Arc<Nv12>, time: i64) -> bool {
        if self.waiting.load(Ordering::Acquire) >= self.room() {
            return false;
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        self.jobs.send(Job::Picture(picture, time)).is_ok()
    }

    /// The next picture needs no other: somebody begins with it. Not every encoder can.
    pub fn key(&self) {
        _ = self.jobs.send(Job::Key);
    }

    /// Makes so many bits a second from now on, if it has a steady rate and `follows`.
    ///
    /// shortcut: only the system's encoders can. One of FFmpeg would have to begin anew, for all who listen to it.
    pub fn rate(&self, rate: u32) {
        _ = self.jobs.send(Job::Rate(rate));
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        _ = self.jobs.send(Job::End);
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

/// Tells what was made: the format once, before the first packet.
pub(crate) struct Telling<'a, F> {
    settings: Settings,
    told: bool,
    out: &'a mut F,
}

impl<F: FnMut(Out)> Telling<'_, F> {
    /// `time`: in Windows' units.
    pub fn tell(&mut self, made: Unpacked, time: i64) {
        if let (false, Some(config)) = (self.told, made.config) {
            self.told = true;
            let Settings { codec, size: (width, height), fps, quality, .. } = self.settings;
            let bitrate = if let Quality::Steady(bitrate) = quality { bitrate } else { 0 };
            (self.out)(Out::Format(VideoFormat { codec, width, height, fps, config, bitrate }));
        }
        if self.told && !made.data.is_empty() {
            self.packet(made.data.into(), time, made.key);
        }
    }

    fn packet(&mut self, data: Arc<[u8]>, time: i64, key: bool) {
        // Rounded: times that Windows cut off would be uneven otherwise.
        let time = (time * i64::from(PICTURE_CLOCK) + SECOND / 2).div_euclid(SECOND);
        (self.out)(Out::Packet(Packet { data, time, key }));
    }
}

/// An encoder that is ready.
enum Work {
    System(Engine),
    Program(Program),
    Memory(Gpu),
}

impl Work {
    fn open(gpu: &Gpu, one: &One, settings: &Settings, tell: &Sender<Job>) -> Result<Self> {
        Ok(match one {
            One::System(found) => Self::System(Engine::open(gpu, found, settings, tell)?),
            One::Program(tool, ffmpeg) => Self::Program(Program::open(gpu, tool, ffmpeg, settings)?),
            One::Memory => Self::Memory(gpu.clone()),
        })
    }
}

pub(crate) fn long((width, height): Size) -> usize {
    width as usize * height as usize * 3 / 2
}

/// How many pictures there are in memory at most. They wait for the sound that belongs before them, which is a second
/// late if one of the sounds is put that much earlier.
fn most(size: Size, fps: u32) -> usize {
    (fps as usize * 5 / 4).min(MEMORY / long(size).max(1)).max(12)
}

/// How many pictures may wait before one is left out: those of half a second. A game that loads something keeps the graphics
/// card busy for longer than usual, and then it has to be made up for.
fn reserve(size: Size, fps: u32) -> usize {
    (fps as usize / 2).min(STARTING / long(size).max(1)).max(WAITING)
}

/// Hands the pictures on as they are. There are never more than so many: one that is too slow for them
/// loses some, and does not fill the memory.
fn in_memory<F: FnMut(Out)>(gpu: &Gpu, todo: &Receiver<Job>, waiting: &AtomicUsize, telling: &mut Telling<F>) -> Result<()> {
    let (mut pool, size): (Vec<Arc<[u8]>>, Size) = (Vec::new(), telling.settings.size);
    telling.tell(Unpacked { config: Some(Vec::new()), ..Unpacked::default() }, 0);
    for job in todo {
        let (picture, time) = match job {
            Job::Picture(picture, time) => (picture, time),
            Job::End => break,
            _ => continue,
        };
        let at = loop {
            if let Some(free) = pool.iter_mut().position(|p| Arc::get_mut(p).is_some()) {
                break free;
            }
            if pool.len() < most(size, telling.settings.fps) {
                pool.push(vec![0; long(size)].into());
            } else {
                thread::sleep(Duration::from_millis(1));
            }
        };
        if let Some(bytes) = Arc::get_mut(&mut pool[at]) {
            picture.read(gpu, bytes)?;
        }
        waiting.fetch_sub(1, Ordering::AcqRel);
        telling.packet(pool[at].clone(), time, true);
    }
    Ok(())
}

/// FFmpeg, which gets the pictures and sends back what it made of them.
struct Program {
    gpu: Gpu,
    codec: Codec,
    fps: u32,
    run: Option<Run>,
}

impl Program {
    fn open(gpu: &Gpu, tool: &Tool, ffmpeg: &Ffmpeg, settings: &Settings) -> Result<Self> {
        let &Settings { codec, size, fps, quality, key, effort, .. } = settings;
        let mut args: Vec<String> = ["-f", "rawvideo", "-pix_fmt", "nv12", "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-s"].map(str::to_owned).into();
        args.extend([format!("{}x{}", size.0, size.1), "-framerate".into(), fps.to_string(), "-i".into(), "pipe:0".into()]);
        args.extend(tool.arguments(&Wish { size, fps, quality, key, effort, profile: "" }, &[]));
        args.extend(["-flush_packets", "1", "-f", Back::<BufReader<std::process::ChildStdout>>::format(codec), "pipe:1"].map(str::to_owned));
        let run = ffmpeg.run(&args, true).map_err(|e| wrong(format!("FFmpeg: {e}")))?;
        Ok(Self { gpu: gpu.clone(), codec, fps, run: Some(run) })
    }

    fn run<F: FnMut(Out)>(&mut self, todo: &mut Receiver<Job>, (waiting, room): (&AtomicUsize, &AtomicUsize), telling: &mut Telling<F>) -> std::result::Result<(), String> {
        let Some(mut run) = self.run.take() else { return Ok(()) };
        let (Some(mut to), Some(from)) = (run.input.take(), run.output.take()) else { return Err("FFmpeg cannot be talked with".into()) };
        // It counts its pictures and not their times, of which some may be missing.
        let times = Mutex::new(VecDeque::new());
        // Since when it has something to do and gives no sign of life.
        let busy = Mutex::new(None);
        let (gpu, given, size, since) = (&self.gpu, &times, telling.settings.size, &busy);
        let usual = reserve(size, telling.settings.fps);
        let (done, over) = channel::<()>();
        let writes = done.clone();
        let (read_back, hangs) = thread::scope(|s| {
            let run = &mut run;
            let watch = s.spawn(move || {
                while over.recv_timeout(Duration::from_millis(200)) == Err(RecvTimeoutError::Timeout) {
                    if since.lock().unwrap().is_some_and(|since: Instant| since.elapsed() > HANGS) {
                        run.stop();
                        return true;
                    }
                }
                false
            });
            s.spawn(move || {
                let _writes = writes;
                let (mut bytes, mut count) = (vec![0; long(size)], 0);
                for job in todo.iter() {
                    let (picture, time) = match job {
                        Job::Picture(picture, time) => (picture, time),
                        Job::End => break,
                        _ => continue,
                    };
                    let done = picture.read(gpu, &mut bytes);
                    let none = waiting.fetch_sub(1, Ordering::AcqRel) == 1;
                    let mut times = given.lock().unwrap();
                    if none && times.len() < count {
                        // Some came back, and no others wait: it has started.
                        room.store(usual, Ordering::Release);
                    }
                    times.push_back(time);
                    drop(times);
                    count += 1;
                    // If it is gone, it says why when it is asked.
                    *since.lock().unwrap() = Some(Instant::now());
                    if done.is_err() || to.write_all(&bytes).is_err() {
                        break;
                    }
                    // Now it may wait for more before it gives something.
                    *since.lock().unwrap() = None;
                }
                *since.lock().unwrap() = Some(Instant::now());
                // Dropped here, `to` says that there are no more.
            });
            let read = || {
                for made in Back::new(BufReader::new(from), self.codec) {
                    let made = made?;
                    if let Some(since) = &mut *busy.lock().unwrap() {
                        *since = Instant::now();
                    }
                    let mut time = if made.data.is_empty() { 0 } else { times.lock().unwrap().pop_front().unwrap_or(0) };
                    if self.codec == Codec::Vvc {
                        // It sends pictures before those that need them, so FFmpeg shows all of them later: by five
                        // pictures, for a group of 32. That is taken back here, or the sound would be early.
                        time -= 5 * SECOND / i64::from(self.fps);
                    }
                    telling.tell(made, time);
                }
                Ok::<(), std::io::Error>(())
            };
            let read_back = read();
            drop(done);
            (read_back, watch.join().unwrap_or(false))
        });
        if hangs {
            return Err("FFmpeg does not answer, so it was stopped".into());
        }
        run.finish(PATIENCE)?;
        read_back.map_err(|e| format!("FFmpeg: {e}"))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::compose::Composer;
    use crate::gpu::Picture;

    /// Encodes three seconds of noise, another every fifth picture, and returns the packets.
    pub fn noise(codec: Codec, ways: Vec<One>, quality: Quality) -> Result<Vec<Packet>> {
        noise_and(codec, ways, quality, |encoder, n| if n == 84 { encoder.key() })
    }

    /// The same, and does something with the encoder after each picture.
    pub fn noise_and(codec: Codec, ways: Vec<One>, quality: Quality, also: impl Fn(&Encoder, i64)) -> Result<Vec<Packet>> {
        let (gpu, size) = (Gpu::new().unwrap(), (640, 360));
        let composer = Composer::new(&gpu).unwrap();
        let (tell, told) = channel();
        let encoder = Encoder::with(&gpu, Settings { codec, size, fps: 30, quality, key: 2, ..Settings::default() }, ways, move |out| tell.send(out).unwrap())?;
        println!("{codec:?} {} {quality:?}", encoder.name);
        for n in 0..90 {
            let mut seed = n as u32 / 5 + 1;
            let pixels: Vec<u8> = std::iter::repeat_with(|| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).take(24 * 14 * 4).collect();
            let (small, large) = (Picture::from_pixels(&gpu, (24, 14), &pixels, true).unwrap(), gpu.canvas(size).unwrap());
            composer.scale(&small, &large).unwrap();
            let picture = Arc::new(Nv12::new(&gpu, size).unwrap());
            composer.convert(&large.picture, &picture).unwrap();
            let began = std::time::Instant::now();
            while !encoder.give(picture.clone(), n * SECOND / 30) {
                thread::sleep(Duration::from_millis(1));
                if began.elapsed() > Duration::from_secs(20) {
                    drop(encoder);
                    panic!("it takes no more: {:?}", told.iter().find_map(|out| if let Out::Failed(why) = out { Some(why) } else { None }));
                }
            }
            also(&encoder, n);
            if n == 60 {
                assert!(Arc::strong_count(&picture) <= 3, "the encoder keeps no more of a picture than it has to");
            }
        }
        drop(encoder);
        Ok(told.iter().filter_map(|out| match out {
            Out::Packet(packet) => Some(packet),
            Out::Format(format) => {
                println!("{:02X?}", format.config);
                assert!(codec != Codec::H264 || format.config[1] == 100, "the high profile");
                None
            }
            Out::Failed(e) => panic!("{e}"),
        }).collect())
    }

    #[test]
    fn a_better_picture_takes_more() {
        engine::start().unwrap();
        // Windows has one of its own.
        let ffmpeg = if cfg!(windows) { None } else { ffmpeg::get() };
        let [low, high] = [30, 85].map(|q| noise(Codec::H264, ways(Codec::H264, "", ffmpeg.as_ref()), Quality::Picture(q)).unwrap().iter().map(|p| p.data.len()).sum::<usize>());
        println!("{low} and {high} bytes");
        assert!(high > low * 3 / 2, "{low} and {high}");
    }

    #[test]
    #[ignore = "needs FFmpeg"]
    fn nothing_is_lost_while_ffmpeg_starts() {
        engine::start().unwrap();
        let (gpu, size) = (Gpu::new().unwrap(), (1920, 1080));
        let ways = ways(Codec::H264, "", ffmpeg::get().as_ref()).into_iter().filter(|one| matches!(one, One::Program(..))).collect();
        let (tell, told) = channel();
        let encoder = Encoder::with(&gpu, Settings { codec: Codec::H264, size, fps: 60, key: 2, ..Settings::default() }, ways, move |out| tell.send(out).unwrap()).unwrap();
        let picture = Arc::new(Nv12::new(&gpu, size).unwrap());
        let taken = (0..60).filter(|n| {
            thread::sleep(Duration::from_millis(16));
            encoder.give(picture.clone(), n * SECOND / 60)
        }).count();
        drop(encoder);
        let made = told.iter().filter(|out| matches!(out, Out::Packet(_))).count();
        assert_eq!((taken, made), (60, 60));
    }

    /// One that takes nothing and says nothing, as if its graphics card were stuck.
    #[cfg(unix)]
    #[test]
    fn an_ffmpeg_that_hangs_is_given_up() {
        let file = std::env::temp_dir().join(format!("umbercast-hangs-{}", std::process::id()));
        let made = std::process::Command::new("sh").args(["-c", "printf '#!/bin/sh\nexec sleep 100\n' > \"$0\" && chmod 700 \"$0\""]).arg(&file).status().unwrap();
        assert!(made.success());
        let ffmpeg = Arc::new(Ffmpeg::pretend(&file));
        let (gpu, size) = (Gpu::new().unwrap(), (640, 360));
        let tool = STREAMED[0].tools.last().unwrap();
        let (tell, told) = channel();
        let encoder = Encoder::with(&gpu, Settings { codec: Codec::H264, size, fps: 30, ..Settings::default() }, vec![One::Program(tool, ffmpeg)], move |out| tell.send(out).unwrap()).unwrap();
        let picture = Arc::new(Nv12::new(&gpu, size).unwrap());
        (0..3).for_each(|n| _ = encoder.give(picture.clone(), n * SECOND / 30));
        let begun = std::time::Instant::now();
        drop(encoder);
        let why = told.iter().find_map(|out| if let Out::Failed(why) = out { Some(why) } else { None }).unwrap();
        assert!(why.contains("does not answer") && begun.elapsed() < HANGS * 2, "{why}");
        std::fs::remove_file(file).unwrap();
    }

    /// Every codec for streams that this FFmpeg has, one after the other as they come back.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn what_ffmpeg_makes_comes_back() {
        engine::start().unwrap();
        let ffmpeg = ffmpeg::get().expect("no FFmpeg");
        println!("{} {}, lasting: {}", ffmpeg.file.display(), ffmpeg.version, ffmpeg.lasting);
        for one in STREAMED {
            for tool in one.tools.iter().filter(|t| ffmpeg.has(t)) {
                for quality in [Quality::Steady(2_000_000), Quality::Picture(60)] {
                    let packets = noise(one.codec, vec![One::Program(tool, ffmpeg.clone())], quality).unwrap();
                    assert_eq!(packets.len(), 90, "{}", tool.name);
                    // H.266 is sent so much before it is shown.
                    let early = if one.codec == Codec::Vvc { 5 } else { 0 };
                    assert!(packets.iter().map(|p| p.time).eq((0..90).map(|n| (n - early) * 3000)), "{}: the times are those of the pictures", tool.name);
                    let keys: Vec<i64> = packets.iter().filter(|p| p.key).map(|p| p.time / 3000 + early).collect();
                    let bits = packets.iter().map(|p| p.data.len() * 8).sum::<usize>() / 3;
                    println!("{} {quality:?}: keys {keys:?}, {bits} bits a second", tool.name);
                    // H.266 has them only where 32 divides.
                    assert!(keys.first() == Some(&0) && keys.iter().any(|k| (32..=64).contains(k)), "one every two seconds: {keys:?}");
                    if let (Quality::Steady(_), Some(_)) = (quality, tool.steady) {
                        // Some take less if the picture needs no more.
                        assert!((300_000..3_200_000).contains(&bits), "{bits}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_card_that_is_busy_for_a_moment_costs_no_picture() {
        assert_eq!([((1920, 1080), 60), ((1280, 720), 30), ((640, 360), 10)].map(|(size, fps)| reserve(size, fps)), [30, 15, WAITING]);
        assert!((WAITING..=21).contains(&reserve((3840, 2160), 120)), "but they do not take all of its memory");
    }

    #[test]
    fn pictures_in_memory_are_never_many() {
        let gpu = Gpu::new().unwrap();
        let picture = Arc::new(Nv12::new(&gpu, (64, 36)).unwrap());
        let (tell, told) = channel();
        let settings = Settings { codec: Codec::Raw, size: (64, 36), fps: 30, ..Settings::default() };
        let encoder = Encoder::start(&gpu, settings, move |out| tell.send(out).unwrap()).unwrap();
        let mut taken = 0;
        for n in 0..200 {
            taken += usize::from(encoder.give(picture.clone(), n * SECOND / 30));
            thread::sleep(Duration::from_millis(1));
        }
        let most = most((64, 36), 30);
        assert!((most..=most + reserve((64, 36), 30) + 1).contains(&taken), "nobody reads them, and {taken} were taken");
        let first: Vec<Out> = told.iter().take(3).collect();
        assert!(matches!(&first[..], [Out::Format(_), Out::Packet(a), Out::Packet(_)] if a.data.len() == 64 * 36 * 3 / 2 && a.key));
        drop(first);
        // Read, they come again.
        let rest = thread::spawn(move || told.iter().count());
        thread::sleep(Duration::from_millis(100));
        assert!(encoder.give(picture, 300 * SECOND / 30));
        drop(encoder);
        assert_eq!(rest.join().unwrap(), taken + 1 - 2);
    }
}
