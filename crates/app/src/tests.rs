//! The whole way: from a scene and a sound to a file and to servers. These need `ffmpeg` and `ffprobe`:
//! `cargo test -p rustyobs -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rusty_core::Codec;
use rusty_core::mix::Line;
use rusty_core::project::{Project, Source};
use rusty_core::rtmp::Address;
use rusty_win::clock::{now, sample};
use rusty_win::gpu::Gpu;
use rusty_win::encode::{Quality, Settings};

use crate::record::Recording;
use crate::reel::Phase;
use crate::stage::Studio;
use crate::stream::{Broadcast, Goal};

/// A folder that goes away with the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rustyobs-{name}-{}", std::process::id()));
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
}

impl Signal {
    fn new() -> Self {
        let mut project = Project::new((1280, 720));
        project.add_input(Source::Color { rgb: [0; 3] }, project.whole());
        let studio = Studio::start(&Gpu::new().unwrap(), &project, 60, || {}).unwrap();
        let line = studio.mixer.fake(99);
        Self { studio, project, line, heard: sample(now()) }
    }

    /// Black and silent for `long`, but white and loud for its first 100 ms.
    fn flash(&mut self, long: Duration) {
        let until = self.heard + 48 * long.as_millis() as i64;
        self.show([255; 3]);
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
        self.project.inputs[0].source = Source::Color { rgb };
        // The sounds stay: only the picture is followed.
        self.studio.show(&self.project);
    }

    fn settings(&self, quality: Quality) -> Settings {
        Settings { size: self.project.canvas, fps: 60, quality, key: 2, ..Settings::default() }
    }
}

/// When the picture turns white and when the sound begins, in milliseconds.
fn onsets(file: &Path) -> (Vec<f64>, Vec<f64>) {
    let file = file.to_str().unwrap();
    let times = run("ffprobe", &["-v", "error", "-select_streams", "v", "-show_entries", "frame=pts_time", "-of", "csv=p=0", file]);
    let times: Vec<f64> = String::from_utf8(times).unwrap().lines().filter_map(|l| l.trim_end_matches(',').parse::<f64>().ok()).map(|t| t * 1000.0).collect();
    let small = run("ffmpeg", &["-v", "error", "-i", file, "-an", "-fps_mode", "passthrough", "-vf", "scale=1:1", "-f", "rawvideo", "-pix_fmt", "gray", "-"]);
    assert_eq!(times.len(), small.len());
    let white = (1..small.len()).filter(|n| small[n - 1] < 128 && small[*n] >= 128).map(|n| times[n]).collect();
    let first = run("ffprobe", &["-v", "error", "-select_streams", "a", "-show_entries", "stream=start_time", "-of", "csv=p=0", file]);
    let first: f64 = String::from_utf8(first).unwrap().trim().trim_end_matches(',').parse().unwrap();
    let pcm = run("ffmpeg", &["-v", "error", "-i", file, "-vn", "-f", "s16le", "-ac", "1", "-ar", "48000", "-"]);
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
    let recording = Recording::start(signal.studio.kit(), signal.settings(Quality::Picture(60)), &folder.0);
    for _ in 0..8 {
        signal.flash(Duration::from_millis(1000));
    }
    recording.stop();
    wait_for("it ends", || recording.status.lock().unwrap().phase == Phase::Off);
    let status = recording.status.lock().unwrap().clone();
    assert_eq!((status.trouble, status.lost), (None, 0));
    let (white, loud) = onsets(&recording.file);
    println!("white {white:.1?}\nloud  {loud:.1?}");
    assert!(white.len() >= 7 && loud.len() >= white.len(), "{} and {}", white.len(), loud.len());
    for at in white {
        let off = loud.iter().map(|l| at - l).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap();
        // The picture changes with the frame after: up to 17 ms, and a little until it is opened.
        assert!((-3.0..30.0).contains(&off), "the picture comes {off} ms after the sound");
    }
    let info = String::from_utf8(run("ffprobe", &["-v", "error", "-show_entries", "stream=codec_name,profile,width,height,avg_frame_rate,color_space,color_range,sample_rate,duration", "-of", "default=nw=1", recording.file.to_str().unwrap()])).unwrap();
    println!("{info}");
    for part in ["codec_name=h264", "profile=High", "width=1280", "avg_frame_rate=60/1", "color_space=bt709", "color_range=tv", "codec_name=aac", "sample_rate=48000"] {
        assert!(info.contains(part), "{part} is missing in {info}");
    }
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
        Goal { id, encoding, address: Address::parse(&format!("rtmp://127.0.0.1:{port}/live")).unwrap(), key: "key".into() }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn every_encoder_makes_files_that_can_be_played() {
    let folder = Folder::new("codecs");
    let mut signal = Signal::new();
    let kit = signal.studio.kit();
    let all = rusty_win::encode::makers().unwrap();
    // All at once, as many as this computer has.
    let recordings: Vec<_> = all.iter().enumerate().map(|(n, maker)| {
        let folder = folder.0.join(n.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let settings = Settings { codec: maker.codec, by: maker.name.clone(), ..signal.settings(Quality::Steady(6_000_000)) };
        (maker, Recording::start(kit.clone(), settings, &folder))
    }).collect();
    for _ in 0..6 {
        signal.flash(Duration::from_millis(1000));
    }
    recordings.iter().for_each(|(_, r)| r.stop());
    for (maker, recording) in recordings {
        wait_for("it ends", || recording.status.lock().unwrap().phase == Phase::Off);
        let status = recording.status.lock().unwrap().clone();
        assert_eq!(status.trouble, None, "{}", maker.label());
        let file = recording.file.to_str().unwrap();
        let info = String::from_utf8(run("ffprobe", &["-v", "error", "-select_streams", "v", "-show_entries", "stream=codec_name,codec_tag_string,avg_frame_rate", "-of", "csv=p=0", file])).unwrap();
        let (white, loud) = onsets(&recording.file);
        println!("{}: {} lost {}, white {white:.0?}", maker.label(), info.trim(), status.lost);
        assert!(info.contains(["h264,avc1", "hevc,hvc1", "av1,av01"][maker.codec as usize]), "{info}");
        assert!(white.len() >= 4, "{}: {white:?}", maker.label());
        for at in &white {
            assert!(loud.iter().any(|l| (-3.0..34.0).contains(&(at - l))), "{}: {at} has no sound in {loud:.0?}", maker.label());
        }
    }
}

#[test]
#[ignore = "needs ffmpeg"]
fn several_platforms_and_a_recording_at_once() {
    let folder = Folder::new("stream");
    let mut servers: Vec<Server> = [19_351, 19_352, 19_354, 19_355].map(|port| Server::start(port, folder.0.join(format!("{port}.mkv")))).into();
    sleep(Duration::from_millis(700));
    let mut signal = Signal::new();
    let recording = Recording::start(signal.studio.kit(), signal.settings(Quality::Picture(60)), &folder.0);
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
    use rusty_core::mp4::{Mp4, Track};
    let folder = Folder::new("click");
    let mut aac = rusty_win::aac::Aac::new(160_000).unwrap();
    let file = folder.0.join("click.mp4");
    let mut mp4 = Mp4::new(std::fs::File::create(&file).unwrap(), vec![Track::Audio(aac.format())]).unwrap();
    for block in 0..100 {
        let sound: Vec<_> = (0..480).map(|n| if block * 480 + n >= 10_000 { [if n % 48 < 24 { 0.8f32 } else { -0.8 }; 2] } else { [0.0; 2] }).collect();
        for packet in aac.encode(&sound).unwrap() {
            mp4.push(0, packet).unwrap();
        }
    }
    mp4.finish().unwrap();
    let pcm = run("ffmpeg", &["-v", "error", "-i", file.to_str().unwrap(), "-f", "s16le", "-ac", "1", "-ar", "48000", "-"]);
    let at = pcm.as_chunks().0.iter().position(|b| i16::from_le_bytes(*b).unsigned_abs() > 8000).unwrap();
    assert!(at.abs_diff(10_000) < 24, "a click at 10000 is heard at {at}");
}
