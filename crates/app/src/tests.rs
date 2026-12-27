//! The whole way: from a scene and a sound to a file and to servers. These need `ffmpeg` and `ffprobe`:
//! `cargo test -p umbercast -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use umbercast_core::codec::{RECORDED, STREAMED, recorded};
use umbercast_core::mix::Line;
use umbercast_core::project::{Project, Source};
use umbercast_core::rtmp::Address;
use umbercast_win::clock::{now, sample};
use umbercast_win::gpu::Gpu;
use umbercast_core::{Codec, Container, Quality};
use umbercast_win::encode::{Backend, Settings};

use crate::film::Take;
use crate::record::{Recording, Replay};
use crate::reel::Phase;
use crate::stage::{Studio, whole};
use crate::stream::{Broadcast, Door, Goal};

/// A folder that goes away with the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("umbercast-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(program: &str, args: &[&str]) -> Vec<u8> {
    let out = Command::new(program).args(args).output().unwrap_or_else(|e| panic!("{program}: {e}"));
    assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// A scene that is all one colour, and a sound that the test makes.
struct Signal {
    studio: Studio,
    project: Project,
    line: Arc<Mutex<Line>>,
    heard: i64,
    light: [u8; 3],
}

impl Signal {
    fn new() -> Self {
        let mut project = Project::new((1280, 720));
        project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
        Self::of(project, 60)
    }

    fn of(project: Project, fps: u32) -> Self {
        let studio = Studio::start(&Gpu::new().unwrap(), &project, fps, std::env::temp_dir().join("umbercast-no-pages"), || {}).unwrap();
        let line = studio.mixer.fake(99);
        Self { studio, project, line, heard: sample(now()), light: [255; 3] }
    }

    /// Black and silent for `long`, but light and loud for its first 100 ms.
    fn flash(&mut self, long: Duration) {
        let until = self.heard + 48 * long.as_millis() as i64;
        self.show(self.light);
        while self.heard < until {
            let into = self.heard - (until - 48 * long.as_millis() as i64);
            if into == 48 * 100 {
                self.show([0; 3]);
            }
            let loud = into < 48 * 100;
            let piece: Vec<_> = (0..480).map(|n| if loud && n % 48 < 24 { [0.5; 2] } else { [0.0; 2] }).collect();
            self.line.lock().unwrap().feed(&piece, self.heard);
            self.heard += 480;
            // On the clock, so that a computer that is busy for a moment does not make all that follows late.
            while sample(now()) < self.heard {
                sleep(Duration::from_millis(1));
            }
        }
    }

    fn show(&mut self, rgb: [u8; 3]) {
        self.project.inputs[0].source = Source::Color { rgb, seen: 1.0 };
        // The sounds stay: only the picture is followed.
        self.studio.show(&self.project, &whole(&self.project), false);
    }

    fn settings(&self, quality: Quality) -> Settings {
        Settings { size: self.project.canvas, fps: 60, quality, key: 2, ..Settings::default() }
    }
}

/// When each picture is shown, in milliseconds, and its colour.
fn pictures(file: &Path) -> Vec<(f64, [u8; 3])> {
    let said = Command::new("ffmpeg").args(["-hide_banner", "-copyts", "-i", file.to_str().unwrap(), "-an", "-fps_mode", "passthrough", "-vf", "format=gbrp,scale=1:1,showinfo", "-f", "null", "-"]).output().unwrap();
    let after = |line: &str, name: &str| line.split_once(name).map(|(_, rest)| rest.to_owned());
    String::from_utf8_lossy(&said.stderr).lines().filter_map(|line| {
        let time: f64 = after(line, "pts_time:")?.split_whitespace().next()?.parse().ok()?;
        let mean: Vec<u8> = after(line, "mean:[")?.split(']').next()?.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        let &[g, b, r] = &mean[..] else { return None };
        Some((time * 1000.0, [r, g, b]))
    }).collect()
}

fn bright([r, g, b]: [u8; 3]) -> bool {
    u32::from(r) * 2 + u32::from(g) * 7 + u32::from(b) >= 1280
}

/// When the picture turns light and when the sound of the first track begins, in milliseconds.
fn onsets(file: &Path) -> (Vec<f64>, Vec<f64>) {
    let white = pictures(file).windows(2).filter(|two| !bright(two[0].1) && bright(two[1].1)).map(|two| two[1].0).collect();
    let file = file.to_str().unwrap();
    // In a file with much in it the sound comes late. Whoever looks no further takes it to begin with the picture.
    let first = run("ffprobe", &["-v", "error", "-probesize", "100M", "-select_streams", "a:0", "-show_entries", "stream=start_time", "-of", "csv=p=0", file]);
    let first: f64 = String::from_utf8(first).unwrap().trim().trim_end_matches(',').parse().unwrap();
    let pcm = run("ffmpeg", &["-v", "error", "-i", file, "-map", "0:a:0", "-f", "s16le", "-ac", "1", "-ar", "48000", "-"]);
    let pcm: Vec<i16> = pcm.as_chunks().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    let (mut loud, mut quiet) = (Vec::new(), 48_000);
    for (n, value) in pcm.iter().enumerate() {
        if value.unsigned_abs() > 4000 {
            if quiet > 4800 {
                loud.push(first * 1000.0 + n as f64 / 48.0);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    (white, loud)
}

fn wait_for(what: &str, until: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !until() {
        assert!(Instant::now() < end, "{what}");
        sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn a_recording_is_whole_and_in_time() {
    let folder = Folder::new("record");
    let mut signal = Signal::new();
    signal.flash(Duration::from_millis(500));
    let recording = Recording::start(signal.studio.kit(), Take { encoding: signal.settings(Quality::Picture(60)), file: Container::Mp4, ..Take::default() }, &folder.0);
    for _ in 0..8 {
        signal.flash(Duration::from_millis(1000));
    }
    recording.stop();
    wait_for("it ends", || recording.status.lock().unwrap().phase == Phase::Off);
    let status = recording.status.lock().unwrap().clone();
    assert_eq!((status.trouble, status.lost), (None, 0));
    let (white, loud) = onsets(&recording.file());
    println!("white {white:.1?}\nloud  {loud:.1?}");
    assert!(white.len() >= 7 && loud.len() >= white.len(), "{} and {}", white.len(), loud.len());
    for at in white {
        let off = loud.iter().map(|l| at - l).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap();
        // The picture changes with the frame after: up to 17 ms, and a little until it is opened.
        assert!((-3.0..30.0).contains(&off), "the picture comes {off} ms after the sound");
    }
    let info = String::from_utf8(run("ffprobe", &["-v", "error", "-show_entries", "stream=codec_name,profile,width,height,avg_frame_rate,color_space,color_range,sample_rate,duration", "-of", "default=nw=1", recording.file().to_str().unwrap()])).unwrap();
    println!("{info}");
    for part in ["codec_name=h264", "profile=High", "width=1280", "avg_frame_rate=60/1", "color_space=bt709", "color_range=tv", "codec_name=aac", "sample_rate=48000"] {
        assert!(info.contains(part), "{part} is missing in {info}");
    }
}

/// What FFmpeg says about a file, a word for each value.
fn probe(file: &Path, args: &[&str]) -> Vec<String> {
    let said = run("ffprobe", &[&["-v", "error", "-of", "csv=p=0"], args, &[file.to_str().unwrap()]].concat());
    String::from_utf8(said).unwrap().split([',', '\r', '\n']).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// A recording that is paused and split by hand, with two tracks and a mark, and a replay of its end.
#[test]
#[ignore = "needs ffmpeg"]
fn a_recording_is_paused_split_and_marked_and_the_end_is_replayed() {
    let folder = Folder::new("parts");
    let mut project = Project::new((640, 360));
    project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
    let mut signal = Signal::of(project, 30);
    // A second sound, which is silent, in a track of its own.
    signal.studio.mixer.fake(98);
    signal.studio.mixer.change(98, |a| a.tracks = 0b100);
    signal.studio.mixer.change(99, |a| a.tracks = 0b1);
    let mut tuning = crate::mixer::Tuning::default();
    (tuning.tracks[0].name, tuning.tracks[2].name, tuning.tracks[2].rate) = ("Voice".into(), "Music".into(), 96);
    signal.studio.mixer.tune(tuning);
    signal.flash(Duration::from_millis(500));
    // FFmpeg cannot be asked for a key picture: there the next file begins with the one that is due, up to a second later.
    let (key, later) = if cfg!(windows) { (2, 0.0) } else { (1, 1000.0) };
    let encoding = Settings { fps: 30, key, ..signal.settings(Quality::Picture(60)) };
    let recordings = [Container::Mp4, Container::Mkv].map(|file| Recording::start(signal.studio.kit(), Take { encoding: encoding.clone(), file, tracks: 0b101, ..Take::default() }, &folder.0));
    let replays = crate::settings::Replays { seconds: 2, ..Default::default() };
    let replay = Replay::start(signal.studio.kit(), Take { encoding: encoding.clone(), file: Container::Mp4, tracks: 0b101, ..Take::default() }, replays, &folder.0).unwrap();
    // Seconds: 3 before the pause, 2 in it, 2 after it, and 3 in the other file.
    for n in 0..10 {
        match n {
            3 => recordings.iter().for_each(|r| r.pause(true)),
            5 => recordings.iter().for_each(|r| r.pause(false)),
            7 => recordings.iter().for_each(Recording::split),
            9 => recordings.iter().for_each(Recording::mark),
            _ => {}
        }
        signal.flash(Duration::from_millis(1000));
        assert_eq!(recordings[0].paused(), (3..5).contains(&n));
    }
    let paused = recordings[0].status.lock().unwrap().long();
    assert!((7.0..8.6).contains(&paused.as_secs_f32()), "without the pause it is {paused:?} long");
    replay.save();
    recordings.iter().for_each(Recording::stop);
    for recording in &recordings {
        wait_for("it ends", || recording.status.lock().unwrap().phase == Phase::Off);
        let status = recording.status.lock().unwrap().clone();
        assert_eq!((status.trouble, status.lost), (None, 0));
        let files = recording.files();
        assert_eq!(files.len(), 2, "{files:?}");
        let long = files.iter().map(|f| {
            assert_eq!(probe(f, &["-select_streams", "a", "-show_entries", "stream=codec_name,sample_rate"]), ["aac", "48000", "aac", "48000"]);
            let names = probe(f, &["-select_streams", "a", "-show_entries", "stream_tags=title,handler_name"]);
            assert!(names.iter().any(|n| n == "Voice") && names.iter().any(|n| n == "Music"), "{names:?}");
            let check = Command::new("ffmpeg").args(["-v", "error", "-i", f.to_str().unwrap(), "-map", "0", "-f", "null", "-"]).output().unwrap();
            assert!(check.stderr.is_empty(), "{}", String::from_utf8_lossy(&check.stderr));
            let (white, loud) = onsets(f);
            println!("white {white:.0?} loud {loud:.0?}");
            assert!(white.len() >= 2 - usize::from(later > 0.0) && white.iter().all(|at| loud.iter().any(|l| (-3.0..45.0).contains(&(at - l)))));
            // At most a moment between two pictures, also where it was paused.
            let times: Vec<f64> = pictures(f).into_iter().map(|(at, _)| at).collect();
            assert!(times.windows(2).all(|two| (30.0..37.0).contains(&(two[1] - two[0]))), "a hole");
            times[times.len() - 1]
        }).collect::<Vec<_>>();
        assert!((4300.0..5300.0 + later).contains(&long[0]) && (2700.0 - later..3400.0).contains(&long[1]), "{long:?}");
        let marks = probe(&files[1], &["-show_chapters", "-show_entries", "chapter=start_time:chapter_tags=title"]);
        let at: f64 = marks[2].parse().unwrap();
        assert!(marks[1] == "Start" && marks[3] == "Chapter 1" && (1.7 - later / 1000.0..2.3).contains(&at), "{marks:?}");
    }
    let mut saved = Vec::new();
    let until = Instant::now() + Duration::from_secs(10);
    while saved.is_empty() && Instant::now() < until {
        saved = replay.saved();
        sleep(Duration::from_millis(20));
    }
    let file = saved.remove(0).unwrap();
    assert!(file.file_name().unwrap().to_string_lossy().starts_with("Replay 20"));
    replay.save();
    let last = replay.end();
    assert!(last.len() == 1 && last[0].is_ok(), "it was wanted just before the end: {last:?}");
    let (white, loud) = onsets(&file);
    let long = pictures(&file).last().unwrap().0;
    println!("replay of {long} ms: {white:.0?} {loud:.0?}");
    assert!((2000.0..4300.0).contains(&long) && !white.is_empty() && white.iter().all(|at| loud.iter().any(|l| (-3.0..45.0).contains(&(at - l)))));
}

/// A server that takes one stream and writes it to a file.
struct Server(Child, PathBuf);

impl Server {
    fn start(port: u16, file: PathBuf) -> Self {
        let url = format!("rtmp://127.0.0.1:{port}/live/key");
        let child = Command::new("ffmpeg").args(["-v", "error", "-y", "-listen", "1", "-i", &url, "-c", "copy"]).arg(&file).stdin(Stdio::null()).spawn().unwrap();
        Self(child, file)
    }

    fn goal(id: u64, port: u16, encoding: Settings) -> Goal {
        Goal { id, encoding, address: Address::parse(&format!("rtmp://127.0.0.1:{port}/live")).unwrap(), key: "key".into(), door: None, track: 0, delay: Duration::ZERO, adapt: true }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

const ORANGE: [u8; 3] = [250, 160, 60];

/// Records with all of these, and looks at the files: they have to be whole, in time, and have the colours that were drawn.
/// A computer that is busy for a moment is late with a picture. What is wrong with Umbercast is wrong each time.
fn record_with(name: &str, mut all: Vec<crate::settings::Settings>) {
    for _ in 0..3 {
        all = wrong_ones(name, &all);
        if all.is_empty() {
            return;
        }
    }
    panic!("{} files are wrong", all.len());
}

/// Records with eight at once.
fn wrong_ones(name: &str, all: &[crate::settings::Settings]) -> Vec<crate::settings::Settings> {
    let (folder, backend) = (Folder::new(name), Backend::look());
    let mut project = Project::new((640, 360));
    project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
    let mut signal = Signal::of(project, 30);
    signal.light = ORANGE;
    let mut wrong = Vec::new();
    for group in all.chunks(8) {
        let recordings: Vec<_> = group.iter().enumerate().map(|(n, settings)| {
            let folder = folder.0.join(n.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            let take = settings.recording((640, 360), &backend).unwrap();
            let what = format!("{} {} by {:?} in {}", settings.record.codec.name(), settings.record.profile, settings.record.by, settings.file.ending());
            (what, settings, Recording::start(signal.studio.kit(), take, &folder))
        }).collect();
        // While the last files were looked at, time went on.
        signal.heard = sample(now());
        for _ in 0..3 {
            signal.flash(Duration::from_millis(900));
        }
        recordings.iter().for_each(|(.., r)| r.stop());
        std::thread::scope(|s| {
            let looked: Vec<_> = recordings.iter().map(|(_, settings, recording)| s.spawn(move || look(settings, recording))).collect();
            for (one, (what, settings, _)) in looked.into_iter().zip(&recordings) {
                match one.join().unwrap_or_else(|_| Err("it cannot be looked at".into())) {
                    Ok(said) => println!("{what}: {said}"),
                    Err(why) => {
                        println!("WRONG {what}: {why}");
                        wrong.push((*settings).clone());
                    }
                }
            }
        });
        drop(recordings);
        // The next ones have the same names.
        (0..group.len()).for_each(|n| _ = std::fs::remove_dir_all(folder.0.join(n.to_string())));
    }
    wrong
}

/// What is wrong with a recording, or what it is like.
fn look(settings: &crate::settings::Settings, recording: &Recording) -> Result<String, String> {
    let end = Instant::now() + Duration::from_secs(40);
    while recording.status.lock().unwrap().phase != Phase::Off {
        if Instant::now() > end {
            return Err("it does not end".into());
        }
        sleep(Duration::from_millis(10));
    }
    let status = recording.status.lock().unwrap().clone();
    if let Some(why) = status.trouble {
        return Err(why);
    }
    let path = recording.file();
    let file = path.to_str().unwrap();
    let check = Command::new("ffmpeg").args(["-v", "error", "-i", file, "-f", "null", "-"]).output().unwrap();
    let said = String::from_utf8_lossy(&check.stderr).lines().take(2).collect::<Vec<_>>().join(" | ");
    if !check.status.success() || !said.is_empty() {
        return Err(format!("it cannot be played without a complaint: {said}"));
    }
    let info = String::from_utf8(run("ffprobe", &["-v", "error", "-show_entries", "stream=codec_name,profile,duration:format=duration,size", "-of", "csv=p=0", file])).unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
    let (white, loud) = onsets(&recording.file());
    if white.is_empty() {
        return Err(format!("the picture does not change: {info}"));
    }
    let late = match settings.record.codec {
        // It has fewer pictures a second.
        Codec::Dv => 60.0,
        // There are no times in an AVI, and FFmpeg shows what NVENC makes a picture later than it could.
        Codec::H264 if settings.file == Container::Avi => 80.0,
        _ => 45.0,
    };
    if let Some(at) = white.iter().find(|at| !loud.iter().any(|l| (-8.0..late).contains(&(**at - l)))) {
        return Err(format!("the picture at {at:.0} has no sound in {loud:.0?}: {info}"));
    }
    let light = pictures(&recording.file()).into_iter().map(|(_, colour)| colour).max_by_key(|c| c.iter().map(|v| u32::from(*v)).sum::<u32>()).unwrap();
    // Those of the wrong standard are 8 away.
    // What Windows' own encoder makes says nothing about its colours: only the file does, and FFmpeg goes by the other.
    let told = settings.record.by != "HEVCVideoExtensionEncoder";
    if told && light.iter().zip(ORANGE).any(|(is, was)| is.abs_diff(was) > 5) {
        return Err(format!("{light:?} is not the colour that was drawn: {info}"));
    }
    Ok(format!("{info}, lost {}, {light:?}, late {:.0?}", status.lost, white.iter().zip(&loud).map(|(w, l)| w - l).collect::<Vec<_>>()))
}

fn recorded_as(codec: Codec, by: &str, file: Container, profile: &str) -> crate::settings::Settings {
    let mut settings = crate::settings::Settings { fps: 30, ..Default::default() };
    settings.record_as(codec);
    (settings.record.by, settings.file, settings.record.profile) = (by.into(), file, profile.into());
    settings
}

/// Every codec for recordings, in every kind of file that it fits into.
#[test]
#[ignore = "needs ffmpeg"]
fn every_codec_is_recorded_in_every_file() {
    let backend = Backend::look();
    let all = RECORDED.iter().filter(|r| backend.has(r.codec)).flat_map(|r| r.files.iter().map(|file| recorded_as(r.codec, "", *file, "")));
    let all: Vec<_> = all.collect();
    println!("{} of {} codecs, {} files", RECORDED.iter().filter(|r| backend.has(r.codec)).count(), RECORDED.len(), all.len());
    record_with("files", all);
}

/// Every encoder there is, and every profile, in the usual file.
#[test]
#[ignore = "needs ffmpeg"]
fn every_encoder_and_profile_is_recorded() {
    let backend = Backend::look();
    let mut all = Vec::new();
    for maker in &backend.makers {
        if let Ok(entry) = recorded(maker.codec) {
            all.extend([false, true].map(|steady| crate::settings::Settings { steady, ..recorded_as(maker.codec, &maker.name, entry.files[0], "") }));
            all.extend(entry.profiles.iter().map(|p| recorded_as(maker.codec, &maker.name, entry.files[0], p.name)));
            if maker.name == "mpeg4" {
                all.push(recorded_as(maker.codec, &maker.name, Container::Mp4, ""));
            }
        }
    }
    // An old SVT-AV1 with a steady rate does not see that a plain picture changes to another plain one. It sees all others.
    let old = backend.ffmpeg.as_ref().is_some_and(|f| !f.lasting);
    all.retain(|s| !(old && s.steady && s.record.by == "libsvtav1"));
    println!("{} encoders", backend.makers.len());
    record_with("encoders", all);
}

/// Every codec for streams, to a server of this computer.
#[test]
#[ignore = "needs ffmpeg"]
fn every_codec_is_streamed() {
    let (folder, backend) = (Folder::new("codecs"), Backend::look());
    let mut project = Project::new((640, 360));
    project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
    let mut signal = Signal::of(project, 30);
    let all: Vec<_> = STREAMED.iter().filter(|s| backend.has(s.codec)).collect();
    let port = |n: usize| 19_361 + n as u16;
    let mut servers: Vec<Server> = (0..all.len()).map(|n| Server::start(port(n), folder.0.join(format!("{n}.flv")))).collect();
    sleep(Duration::from_millis(700));
    let goals = all.iter().enumerate().map(|(n, s)| Server::goal(n as u64, port(n), Settings { codec: s.codec, size: (640, 360), fps: 30, quality: Quality::Steady(3_000_000), key: 2, ..Settings::default() }));
    let broadcast = Broadcast::start(signal.studio.kit(), goals.collect());
    for _ in 0..8 {
        signal.flash(Duration::from_millis(1000));
    }
    for (channel, one) in broadcast.channels.iter().zip(&all) {
        let status = channel.status.lock().unwrap().clone();
        assert_eq!((status.phase, status.trouble), (Phase::On, None), "{}", one.codec.name());
    }
    drop(broadcast);
    for (server, one) in servers.iter_mut().zip(all) {
        // It was sent. But FFmpeg does not know it in a stream, so nobody here can look at it.
        if one.codec == Codec::Vp8 {
            continue;
        }
        assert!(server.0.wait().unwrap().success(), "{}", one.codec.name());
        let info = String::from_utf8(run("ffprobe", &["-v", "error", "-select_streams", "v", "-show_entries", "stream=codec_name", "-of", "csv=p=0", server.1.to_str().unwrap()])).unwrap();
        let (white, loud) = onsets(&server.1);
        println!("{}: {}, white {white:.0?}, loud {loud:.0?}", one.codec.name(), info.trim());
        assert!(white.len() >= 2, "{}", one.codec.name());
        for at in white {
            assert!(loud.iter().any(|l| (-8.0..60.0).contains(&(at - l))), "{}: {at} has no sound in {loud:.0?}", one.codec.name());
        }
    }
}

/// Viewers see everything later, and all of it: also what was on when it ended.
#[test]
#[ignore = "needs ffmpeg"]
fn a_stream_with_a_delay_ends_when_all_was_seen() {
    let folder = Folder::new("delay");
    let mut server = Server::start(19_371, folder.0.join("late.mkv"));
    let mut project = Project::new((640, 360));
    project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
    let mut signal = Signal::of(project, 30);
    sleep(Duration::from_millis(700));
    let encoding = Settings { fps: 30, ..signal.settings(Quality::Steady(2_000_000)) };
    let mut broadcast = Broadcast::start(signal.studio.kit(), vec![Goal { delay: Duration::from_secs(4), ..Server::goal(1, 19_371, encoding) }]);
    let phase = |b: &Broadcast| b.channels[0].status.lock().unwrap().phase;
    for n in 0..8 {
        signal.flash(Duration::from_millis(1000));
        match n {
            1 => assert_eq!(phase(&broadcast), Phase::Starting, "there is nothing to send yet"),
            7 => assert_eq!(phase(&broadcast), Phase::On),
            _ => {}
        }
    }
    let since = Instant::now();
    broadcast.leave();
    wait_for("it ends", || phase(&broadcast) == Phase::Off);
    assert!((3500..5000).contains(&since.elapsed().as_millis()), "after {:?}", since.elapsed());
    drop(broadcast);
    assert!(server.0.wait().unwrap().success());
    let (white, loud) = onsets(&server.1);
    println!("white {white:.0?} loud {loud:.0?}");
    assert!(white.len() >= 6 && white.iter().all(|at| loud.iter().any(|l| (-3.0..45.0).contains(&(at - l)))));
}

/// 3 Mbit of a stream of 6 arrive. As long as another platform gets all of it, that one keeps it. FFmpeg's encoders, which the
/// other systems use, cannot do that.
#[cfg(windows)]
#[test]
#[ignore = "needs ffmpeg"]
fn a_stream_gets_fewer_bits_on_a_slow_connection_and_takes_none_from_others() {
    use crate::stream::tests::{taker, taker_of};
    use umbercast_core::project::Media;
    let folder = Folder::new("slow");
    let film = folder.0.join("noise.mp4");
    let noise = "color=gray:s=640x360:r=30:d=3,noise=alls=100:allf=t";
    assert!(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", noise, "-c:v", "libx264", "-qp", "24"]).arg(&film).stdin(Stdio::null()).status().unwrap().success());
    let mut project = Project::new((640, 360));
    project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
    project.add_input(Source::Media(Media { files: vec![film], looped: true, ..Media::default() }), project.whole());
    let mut signal = Signal::of(project, 30);
    signal.flash(Duration::from_secs(1));
    let encoding = Settings { fps: 30, ..signal.settings(Quality::Steady(6_000_000)) };
    let goals = [taker_of(37_500), taker()].iter().zip(1..).map(|(place, id)| Server::goal(id, place.port(), encoding.clone())).collect();
    let mut broadcast = Broadcast::start(signal.studio.kit(), goals);
    let status = |b: &Broadcast, n: usize| b.channels[n].status.lock().unwrap().clone();
    for _ in 0..20 {
        signal.flash(Duration::from_secs(1));
        if status(&broadcast, 0).lost > 0 {
            break;
        }
    }
    let (slow, fast) = (status(&broadcast, 0), status(&broadcast, 1));
    println!("both: {slow:?} {fast:?}");
    assert!(slow.lost > 0 && slow.less.is_none(), "the other one can carry all: {slow:?}");
    assert!((fast.lost, fast.less) == (0, None), "{fast:?}");

    broadcast.remove(2);
    signal.flash(Duration::from_secs(9));
    let lower = status(&broadcast, 0);
    signal.flash(Duration::from_secs(5));
    let settled = status(&broadcast, 0);
    println!("alone: {lower:?} {settled:?}");
    assert!(settled.less.is_some_and(|rate| (1_400_000..3_000_000).contains(&rate)), "{settled:?}");
    assert_eq!((settled.phase, settled.lost), (Phase::On, lower.lost), "nothing is left out any more");
}

/// For whoever receives it, a stream that goes back and then on to what is new is one like any other.
#[test]
#[ignore = "needs ffmpeg"]
fn a_delay_that_comes_and_goes_leaves_no_hole_in_a_stream() {
    let folder = Folder::new("jumps");
    let mut server = Server::start(19_372, folder.0.join("jumps.mkv"));
    let mut project = Project::new((640, 360));
    project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
    let mut signal = Signal::of(project, 30);
    sleep(Duration::from_millis(700));
    let encoding = Settings { fps: 30, key: 1, ..signal.settings(Quality::Steady(2_000_000)) };
    let broadcast = Broadcast::start(signal.studio.kit(), vec![Server::goal(1, 19_372, encoding)]);
    broadcast.keep(Duration::from_secs(3));
    let mut kept = Vec::new();
    for n in 0..12 {
        match n {
            5 => broadcast.set_delay(Duration::from_secs(3)),
            9 => broadcast.set_delay(Duration::ZERO),
            _ => {}
        }
        signal.flash(Duration::from_millis(1000));
        kept.push(broadcast.kept().as_secs_f32());
    }
    drop(broadcast);
    assert!(server.0.wait().unwrap().success());
    println!("kept {kept:.1?}");
    assert!(kept[4] >= 3.0 && kept[9] < 2.0, "what waited is gone");
    let check = Command::new("ffmpeg").args(["-v", "warning", "-i", server.1.to_str().unwrap(), "-f", "null", "-"]).output().unwrap();
    let said = String::from_utf8_lossy(&check.stderr);
    // The newest FFmpeg says that about its own work.
    assert!(said.lines().all(|line| line.is_empty() || line.contains("Discarding stream metadata")), "{said}");
    let times: Vec<f64> = pictures(&server.1).into_iter().map(|(at, _)| at).collect();
    let steps = times.windows(2).map(|two| two[1] - two[0]);
    let (least, most) = steps.fold((f64::MAX, 0.0), |(least, most): (f64, f64), step| (least.min(step), most.max(step)));
    let (white, mut loud) = onsets(&server.1);
    // Where it jumps the sound pauses for a moment, which is not in what was counted.
    let sound: Vec<f64> = probe(&server.1, &["-select_streams", "a", "-show_entries", "packet=pts_time"]).iter().map(|at| at.parse::<f64>().unwrap() * 1000.0).collect();
    let holes: Vec<(f64, f64)> = sound.windows(2).map(|two| (two[0], two[1] - two[0] - 1024.0 / 48.0)).filter(|(_, long)| long.abs() > 5.0).collect();
    loud.iter_mut().for_each(|at| *at += holes.iter().filter(|(when, _)| when < at).map(|(_, long)| long).sum::<f64>());
    println!("holes {holes:.0?}");
    assert!(holes.len() <= 2 && holes.iter().all(|(_, long)| (0.0..60.0).contains(long)));
    println!("{least:.0} to {most:.0} ms from one to the next, {:.0} ms long, white {white:.0?} loud {loud:.0?}", times[times.len() - 1]);
    // Of twelve seconds, less what it took to connect.
    assert!(least > 0.0 && most < 90.0 && times[times.len() - 1] > 9_000.0);
    // It can land in the last picture of a flash, whose sound is over.
    let landed = |at: &f64| holes.iter().any(|(when, _)| (0.0..150.0).contains(&(at - when)));
    assert!(white.len() >= 8 && white.iter().all(|at| landed(at) || loud.iter().any(|l| (-10.0..60.0).contains(&(at - l)))));
}

#[test]
#[ignore = "needs ffmpeg"]
fn what_is_hidden_is_black_and_silent_and_nothing_else_is() {
    let folder = Folder::new("hidden");
    let mut signal = Signal::new();
    let recording = Recording::start(signal.studio.kit(), Take { encoding: signal.settings(Quality::Picture(60)), file: Container::Mp4, ..Take::default() }, &folder.0);
    // Six flashes with their tone, and nobody sees or hears the third and the fourth.
    for n in 0..6 {
        match n {
            2 => signal.studio.hide(true),
            4 => signal.studio.hide(false),
            _ => {}
        }
        signal.flash(Duration::from_millis(1000));
    }
    let file = recording.file();
    drop(recording);
    let (white, loud) = onsets(&file);
    println!("white {white:.0?} loud {loud:.0?}");
    assert!((3..=4).contains(&white.len()) && loud.len() >= white.len());
    // Two seconds and one more are missing between the two before and the two after it.
    for onsets in [&white, &loud] {
        let holes: Vec<f64> = onsets.windows(2).map(|two| two[1] - two[0]).filter(|step| *step > 1500.0).collect();
        assert!(holes.len() == 1 && (2900.0..3100.0).contains(&holes[0]), "{holes:?}");
    }
}

/// Stands for a platform that says where the stream goes, and counts what it is asked.
struct Porter(Result<u16, String>, Mutex<[u32; 2]>);

impl Door for Porter {
    fn open(&self) -> Result<(Address, String), String> {
        self.1.lock().unwrap()[0] += 1;
        self.0.clone().map(|port| (Server::goal(1, port, Settings::default()).address, "key".into()))
    }

    fn close(&self) {
        self.1.lock().unwrap()[1] += 1;
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn a_platform_is_asked_where_the_stream_goes() {
    let folder = Folder::new("door");
    let mut server = Server::start(19_373, folder.0.join("door.mkv"));
    let mut project = Project::new((640, 360));
    project.add_input(Source::Color { rgb: [0; 3], seen: 1.0 }, project.whole());
    let mut signal = Signal::of(project, 30);
    sleep(Duration::from_millis(700));
    let encoding = Settings { fps: 30, ..signal.settings(Quality::Steady(2_000_000)) };
    let doors = [Porter(Ok(19_373), Mutex::default()), Porter(Err("log in again".into()), Mutex::default())].map(Arc::new);
    // Where it would go without being asked, nobody is.
    let goals = doors.iter().zip(1..).map(|(door, id)| Goal { key: String::new(), door: Some(door.clone()), ..Server::goal(id, 9, encoding.clone()) }).collect();
    let broadcast = Broadcast::start(signal.studio.kit(), goals);
    // It begins with a key picture, and there is one every two seconds.
    for _ in 0..5 {
        signal.flash(Duration::from_millis(700));
    }
    let status = |n: usize| broadcast.channels[n].status.lock().unwrap().clone();
    assert_eq!((status(0).phase, status(1).phase, status(1).trouble.as_deref()), (Phase::On, Phase::Off, Some("log in again")));
    drop(broadcast);
    assert!(server.0.wait().unwrap().success());
    wait_for("both are told that it is over", || doors.iter().all(|door| *door.1.lock().unwrap() == [1, 1]));
}

#[test]
#[ignore = "needs ffmpeg"]
fn several_platforms_and_a_recording_at_once() {
    let folder = Folder::new("stream");
    let mut servers: Vec<Server> = [19_351, 19_352, 19_354, 19_355].map(|port| Server::start(port, folder.0.join(format!("{port}.mkv")))).into();
    sleep(Duration::from_millis(700));
    let mut signal = Signal::new();
    let recording = Recording::start(signal.studio.kit(), Take { encoding: signal.settings(Quality::Picture(60)), file: Container::Mp4, ..Take::default() }, &folder.0);
    let settings = Settings { size: (960, 540), quality: Quality::Steady(3_000_000), ..signal.settings(Quality::Picture(0)) };
    let other = |codec| Settings { codec, size: (640, 360), ..settings.clone() };
    // The third is nobody: the others must not notice. The last two have encoders of their own.
    let goals = vec![Server::goal(1, 19_351, settings.clone()), Server::goal(2, 19_352, settings.clone()), Server::goal(3, 19_353, settings.clone()), Server::goal(4, 19_354, other(Codec::Hevc)), Server::goal(5, 19_355, other(Codec::Av1))];
    let mut broadcast = Broadcast::start(signal.studio.kit(), goals);
    for n in 0..10 {
        signal.flash(Duration::from_millis(1000));
        if n == 6 {
            let phases: Vec<Phase> = broadcast.channels.iter().map(|c| c.status.lock().unwrap().phase).collect();
            assert_eq!(phases, [Phase::On, Phase::On, Phase::Again, Phase::On, Phase::On]);
            assert_eq!(signal.studio.shared.outputs.lock().unwrap().len(), 4, "the first three share theirs");
            broadcast.remove(1);
        }
    }
    drop(broadcast);
    drop(recording);
    let mut found = Vec::new();
    let long: Vec<f64> = servers.iter_mut().map(|server| {
        assert!(server.0.wait().unwrap().success());
        let (white, loud) = onsets(&server.1);
        println!("white {white:.1?}\nloud  {loud:.1?}");
        // The size of a picture: the head of AV1 may name a larger one, the largest that could come.
        let info = String::from_utf8(run("ffprobe", &["-v", "error", "-select_streams", "v", "-read_intervals", "%+#1", "-show_entries", "stream=codec_name:frame=width", "-of", "default=nk=1:nw=1", server.1.to_str().unwrap()])).unwrap();
        let info: std::collections::BTreeSet<&str> = info.split_whitespace().collect();
        found.push(info.into_iter().collect::<Vec<_>>().join(" "));
        for at in &white {
            assert!(loud.iter().any(|l| (-3.0..32.0).contains(&(at - l))), "{at} has no sound");
        }
        assert!(white.len() >= 4);
        white[white.len() - 1]
    }).collect();
    assert!(long[1] > long[0] + 2000.0, "the first was ended before: {long:?}");
    assert_eq!(found, ["960 h264", "960 h264", "640 hevc", "640 av1"]);
}

#[test]
#[ignore = "needs ffmpeg"]
fn a_click_is_where_it_was() {
    use umbercast_core::mp4::{Mp4, Track};
    let folder = Folder::new("click");
    let mut aac = umbercast_win::aac::Aac::new(160_000).unwrap();
    let file = folder.0.join("click.mp4");
    let mut mp4 = Mp4::new(std::fs::File::create(&file).unwrap(), vec![Track::Audio(aac.format())]).unwrap();
    let mut packets = Vec::new();
    for block in 0..100 {
        let sound: Vec<_> = (0..480).map(|n| if block * 480 + n >= 10_000 { [if n % 48 < 24 { 0.8f32 } else { -0.8 }; 2] } else { [0.0; 2] }).collect();
        packets.extend(aac.encode(&sound).unwrap());
    }
    // FFmpeg gives them in its own time.
    let end = Instant::now() + Duration::from_secs(10);
    while packets.len() < 20 && Instant::now() < end {
        sleep(Duration::from_millis(5));
        packets.extend(aac.encode(&[]).unwrap());
    }
    packets.into_iter().for_each(|packet| mp4.push(0, packet).unwrap());
    mp4.finish().unwrap();
    let pcm = run("ffmpeg", &["-v", "error", "-i", file.to_str().unwrap(), "-f", "s16le", "-ac", "1", "-ar", "48000", "-"]);
    let at = pcm.as_chunks().0.iter().position(|b| i16::from_le_bytes(*b).unsigned_abs() > 8000).unwrap();
    assert!(at.abs_diff(10_000) < 24, "a click at 10000 is heard at {at}");
}

/// What it costs, to compare before and after a change: how much of one processor, how many pictures did not come, and how
/// much memory. Others that keep the computer busy make it slower, but hardly change what Umbercast itself needs.
#[test]
#[ignore = "takes a minute; needs ffmpeg, and to be alone"]
fn what_it_costs() {
    use umbercast_core::project::Text;
    use umbercast_win::clock::used;
    let long = Duration::from_secs(std::env::var("UMBERCAST_LONG").ok().and_then(|s| s.parse().ok()).unwrap_or(8));
    let folder = Folder::new("costs");
    let ports = [19_381, 19_382, 19_383];
    let _servers: Vec<Server> = ports.map(|port| Server::start(port, folder.0.join(format!("{port}.mkv")))).into();
    let mut project = Project::new((1920, 1080));
    project.add_input(Source::Color { rgb: [30, 60, 90], seen: 1.0 }, project.whole());
    project.add_input(Source::Text(Text { text: "Starting soon".into(), ..Text::default() }), project.whole());
    let mut signal = Signal::of(project, 60);
    let measure = |signal: &mut Signal, what: &str| {
        signal.heard = sample(now());
        signal.flash(Duration::from_secs(1));
        let shared = signal.studio.shared.clone();
        let count = || [&shared.frames, &shared.missed].map(|n| n.load(std::sync::atomic::Ordering::Relaxed));
        let (from, (busy, _), before) = (Instant::now(), used(), count());
        while from.elapsed() < long {
            signal.flash(Duration::from_secs(1));
        }
        let (real, (after, memory), now) = (from.elapsed(), used(), count());
        println!("{what:<28} {:5.1} % of a processor, {:3} pictures a second, {:3} missed, {:4} MB", (after - busy).as_secs_f64() / real.as_secs_f64() * 100.0, (now[0] - before[0]) / real.as_secs().max(1), now[1] - before[1], memory >> 20);
    };
    measure(&mut signal, "the window is seen");
    signal.studio.shared.watched.store(false, std::sync::atomic::Ordering::Relaxed);
    measure(&mut signal, "it is minimized");
    let recording = Recording::start(signal.studio.kit(), Take { encoding: signal.settings(Quality::Picture(60)), file: Container::Mp4, ..Take::default() }, &folder.0);
    measure(&mut signal, "it records");
    let encoding = Settings { quality: Quality::Steady(6_000_000), ..signal.settings(Quality::Picture(0)) };
    let broadcast = Broadcast::start(signal.studio.kit(), ports.iter().zip(1..).map(|(port, id)| Server::goal(id, *port, encoding.clone())).collect());
    measure(&mut signal, "and streams to three");
    assert!(broadcast.channels.iter().all(|c| c.status.lock().unwrap().phase == Phase::On));
    signal.studio.shared.watched.store(true, std::sync::atomic::Ordering::Relaxed);
    measure(&mut signal, "and the window is seen");
    drop(broadcast);
    drop(recording);
    for n in 0..12 {
        drop(Recording::start(signal.studio.kit(), Take { encoding: signal.settings(Quality::Picture(60)), file: Container::Mp4, ..Take::default() }, &folder.0));
        if n % 4 == 3 {
            println!("after {:2} more recordings: {} MB", n + 1, used().1 >> 20);
        }
    }
}

/// A game that wants all of the processor, or all of the graphics card. A program of its own, as it is programs that Windows prefers.
#[cfg(windows)]
#[test]
#[ignore = "only for the one below, which starts it"]
fn the_heavy_game() {
    use umbercast_core::geometry::Rect;
    use umbercast_win::compose::{Composer, Fill};
    let Ok(wants) = std::env::var("UMBERCAST_GAME") else { return };
    // Also if nobody ends it.
    let until = Instant::now() + Duration::from_secs(15);
    std::thread::scope(|s| {
        if wants == "processor" {
            for _ in 0..std::thread::available_parallelism().unwrap().get() * 3 {
                s.spawn(|| while Instant::now() < until { std::hint::black_box(0); });
            }
            return;
        }
        // Two, so that there is always something left to draw.
        for _ in 0..2 {
            s.spawn(|| {
                let gpu = Gpu::new().unwrap();
                let (composer, large, small) = (Composer::new(&gpu).unwrap(), gpu.canvas((3840, 2160)).unwrap(), gpu.canvas((16, 16)).unwrap());
                let stone = umbercast_win::gpu::Picture::from_pixels(&gpu, (2048, 2048), &vec![90; 2048 * 2048 * 4], true).unwrap();
                let whole = [(0.0, 0.0), (3840.0, 0.0), (0.0, 2160.0), (3840.0, 2160.0)];
                // As much as takes a slow game's time for one picture, and then always the same. But each second it loads something.
                let (mut layers, mut long, mut loaded) = (20, 0.0, Instant::now());
                while Instant::now() < until {
                    let begun = Instant::now();
                    let loads = long >= 0.025 && loaded.elapsed() > Duration::from_secs(1);
                    if loads {
                        loaded = begun;
                    }
                    composer.paint(&large, (3840, 2160), (0..if loads { layers * 8 } else { layers }).map(|_| (Fill::Picture(&stone, Rect::new(0.0, 0.0, 1.0, 1.0)), whole, 0.5))).unwrap();
                    composer.scale(&large.picture, &small).unwrap();
                    // Only then is all of it drawn.
                    gpu.read(&small).unwrap();
                    if long < 0.025 && layers < 1500 {
                        long = begun.elapsed().as_secs_f64();
                        layers += layers / 4;
                    }
                }
            });
        }
    });
}

#[cfg(windows)]
#[test]
#[ignore = "takes the whole computer for some seconds, and needs ffmpeg"]
fn a_heavy_game_takes_no_pictures() {
    use std::os::windows::process::CommandExt;
    use umbercast_core::filter::{Filter, Kind};
    let folder = Folder::new("game");
    // Something that moves everywhere, as a game does.
    let noise = folder.0.join("noise.bmp");
    run("ffmpeg", &["-v", "error", "-f", "lavfi", "-i", "nullsrc=s=480x270,geq=random(1)*255:128:128", "-frames:v", "1", "-vf", "scale=1920:1080", noise.to_str().unwrap()]);
    let mut project = Project::new((1920, 1080));
    let layer = project.add_input(Source::Picture { file: noise }, project.whole());
    let input = project.layer(layer).unwrap().input;
    project.input_mut(input).unwrap().filters.push(Filter { id: 1, name: String::new(), on: true, kind: Kind::Scroll { across: 700.0, down: 300.0, repeat: true } });
    let mut signal = Signal::of(project, 60);
    // Somebody reads pictures back all the time, as the virtual camera does.
    let (gpu, over) = (signal.studio.gpu.clone(), std::sync::atomic::AtomicBool::new(false));
    let small = gpu.canvas((16, 16)).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| while !over.load(std::sync::atomic::Ordering::Relaxed) { gpu.read(&small).unwrap(); });
        let found: Vec<(&str, f64)> = [("card", ""), ("card", "libx264"), ("processor", "libx264")].map(|(wants, by)| {
            let mut game = Command::new(std::env::current_exe().unwrap()).args(["--ignored", "--exact", "tests::the_heavy_game"])
                .env("UMBERCAST_GAME", wants).creation_flags(0x20).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            sleep(Duration::from_secs(2));
            signal.heard = sample(now());
            let encoding = Settings { by: by.into(), first: true, ..signal.settings(Quality::Picture(60)) };
            let recording = Recording::start(signal.studio.kit(), Take { encoding, file: Container::Mp4, ..Take::default() }, &folder.0);
            signal.flash(Duration::from_secs(6));
            drop(recording);
            _ = game.kill();
            game.wait().unwrap();
            let file = std::fs::read_dir(&folder.0).unwrap().map(|f| f.unwrap().path()).find(|f| f.extension().is_some_and(|e| e == "mp4")).unwrap();
            let said = run("ffprobe", &["-v", "error", "-count_packets", "-select_streams", "v", "-show_entries", "stream=duration,nb_read_packets", "-of", "csv=p=0", file.to_str().unwrap()]);
            std::fs::remove_file(file).unwrap();
            let said = String::from_utf8_lossy(&said);
            // From its first picture on: an encoder needs longer to begin beside a game.
            let (long, count) = said.trim().split_once(',').map(|(long, count)| (long.parse::<f64>().unwrap(), count.parse::<f64>().unwrap())).unwrap();
            let there = if long > 4.0 { count / (long * 60.0) } else { 0.0 };
            println!("beside a game that wants the {wants}, {by:<7}: {:.1} % of {long:.1} s", there * 100.0);
            (wants, there)
        }).into();
        over.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(found.iter().all(|(_, there)| *there > 0.95), "{found:?}");
    });
}
