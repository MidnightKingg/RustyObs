//! Webcams and capture cards: the kernel says which there are, and FFmpeg takes their pictures.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use umbercast_core::project::{Mode, Size};

use crate::ffmpeg::{self, Run};
use crate::gpu::{Gpu, Picture};
use crate::pool::Pool;
use crate::slide::Tools;
use crate::v4l::{self, GIVES, KINDS, RATES, SIZES, TRY, ask, code};
use crate::video::Planes;
use crate::{Result, say, wrong};

/// How long FFmpeg may take to end after its last picture.
const PATIENCE: Duration = Duration::from_secs(2);

/// The kinds of pictures that cameras make, and what FFmpeg calls them.
/// shortcut: none that are films already, as H.264. Add them for a camera that is large and smooth only so.
const KNOWN: [(&[u8; 4], &str); 9] = [
    (b"YUYV", "yuyv422"),
    (b"UYVY", "uyvy422"),
    (b"NV12", "nv12"),
    (b"YU12", "yuv420p"),
    (b"RGB3", "rgb24"),
    (b"BGR3", "bgr24"),
    (b"GREY", "gray"),
    (b"MJPG", "mjpeg"),
    (b"JPEG", "mjpeg"),
];

#[derive(Clone, Debug)]
pub struct Device {
    /// Stays the same when it is plugged in again.
    pub id: String,
    pub name: String,
}

/// The name that the system gives to this file for as long as it is the same camera, or at least the same socket.
fn lasting(file: &Path) -> String {
    let same = |folder: &str| {
        let mut all: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|link| link.canonicalize().is_ok_and(|to| to == file)).collect();
        all.sort();
        all.into_iter().next()
    };
    let name = same("/dev/v4l/by-id").or_else(|| same("/dev/v4l/by-path"));
    name.as_deref().unwrap_or(file).to_string_lossy().into_owned()
}

/// All but the camera of Umbercast itself, which would film what it shows.
pub fn devices() -> Vec<Device> {
    v4l::nodes().into_iter().filter(|n| n.can & GIVES != 0 && n.name != crate::camera::NAME).map(|n| Device { id: lasting(&n.file), name: n.name }).collect()
}

/// The camera that other programs call by one of its files.
pub fn called(what: &str) -> Option<String> {
    let file = Path::new(what).canonicalize().ok()?;
    devices().into_iter().map(|d| d.id).find(|id| Path::new(id).canonicalize().is_ok_and(|f| f == file))
}

/// What a camera is asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Way {
    kind: &'static str,
    code: u32,
    size: Size,
    /// So many pictures in so many seconds, if it says that.
    rate: Option<(u32, u32)>,
}

impl Way {
    fn fps(&self) -> u32 {
        self.rate.map_or(30, |(count, seconds)| count / seconds.max(1))
    }

    /// The best is smooth first, then large, up to 1080p. What was not made smaller is better among the same.
    fn score(&self) -> impl Ord + use<> {
        let ((wide, high), fps) = (self.size, self.fps());
        (fps >= 24, wide.min(1920) * high.min(1080), high <= 1080, fps.min(60), self.kind != "mjpeg")
    }

    /// All that this camera can do.
    fn all(camera: &fs::File) -> Vec<Self> {
        let mut all = Vec::new();
        for n in 0.. {
            let mut about = [0; 16];
            (about[0], about[1]) = (n, GIVES);
            if ask(camera, KINDS, &mut about).is_err() {
                break;
            }
            let Some((_, kind)) = KNOWN.iter().find(|(letters, _)| code(letters) == about[11]) else { continue };
            for size in sizes(camera, about[11]) {
                all.extend(rates(camera, about[11], size).into_iter().map(|rate| Self { kind, code: about[11], size, rate }));
            }
        }
        all
    }

    /// What FFmpeg is told to get pictures of it, and to make of them what is drawn here.
    fn arguments(&self, camera: &fs::File, file: &Path) -> Vec<String> {
        let ((wide, high), matrix) = (self.size, self.matrix(camera));
        let mut all = format!("-nostdin -fflags nobuffer -threads 1 -f v4l2 -input_format {} -video_size {wide}x{high}", self.kind);
        if let Some((count, seconds)) = self.rate {
            all += &format!(" -framerate {count}/{seconds}");
        }
        let after = format!("-an -vf scale=in_color_matrix={matrix}:out_color_matrix=bt709:out_range=tv,format=nv12 -fps_mode passthrough -f rawvideo pipe:1");
        all.split(' ').chain(["-i"]).map(str::to_owned).chain([file.display().to_string()]).chain(after.split(' ').map(str::to_owned)).collect()
    }

    /// How the colours of its pictures were made: as webcams do, if it does not say that it does as television does.
    fn matrix(&self, camera: &fs::File) -> &'static str {
        let mut about = [0; 52];
        (about[0], about[2], about[3], about[4]) = (GIVES, self.size.0, self.size.1, self.code);
        // The structure begins with what it is for, and a gap.
        let told = ask(camera, TRY, &mut about).map(|()| (about[8], about[11]));
        match told {
            Ok((3, 0) | (_, 2 | 4)) if self.kind != "mjpeg" => "bt709",
            Ok((10, 0) | (_, 6 | 7)) if self.kind != "mjpeg" => "bt2020",
            _ => "bt601",
        }
    }
}

fn sizes(camera: &fs::File, kind: u32) -> Vec<Size> {
    let mut all = Vec::new();
    for n in 0.. {
        let mut about = [0; 11];
        (about[0], about[1]) = (n, kind);
        if ask(camera, SIZES, &mut about).is_err() {
            break;
        }
        if about[2] != 1 {
            // Any between two: the largest up to 1080p.
            let most = |[least, most, step]: [u32; 3], wanted: u32| least + (wanted.clamp(least, most.max(least)) - least) / step.max(1) * step.max(1);
            return vec![(most([about[3], about[4], about[5]], 1920), most([about[6], about[7], about[8]], 1080))];
        }
        all.push((about[3], about[4]));
    }
    all
}

/// How many pictures there are a second at this size. One that does not say so has one answer: nothing.
fn rates(camera: &fs::File, kind: u32, size: Size) -> Vec<Option<(u32, u32)>> {
    let mut all = Vec::new();
    for n in 0.. {
        let mut about = [0; 13];
        (about[0], about[1], about[2], about[3]) = (n, kind, size.0, size.1);
        if ask(camera, RATES, &mut about).is_err() {
            break;
        }
        // It says how long one picture takes: for any between two, first the shortest.
        let (count, seconds) = (about[6], about[5]);
        let any = about[4] != 1;
        all.push((count > 0 && seconds > 0).then_some(if any && count / seconds.max(1) > 60 { (60, 1) } else { (count, seconds) }));
        if any {
            break;
        }
    }
    if all.is_empty() { vec![None] } else { all }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<Picture>>,
    trouble: Mutex<Option<String>>,
    run: Mutex<Option<Run>>,
}

/// Films until it is dropped. If the camera goes away, waits until it is back.
pub struct Webcam(Arc<Shared>);

impl Webcam {
    /// `device`: its id, or nothing for the first.
    ///
    /// shortcut: it always takes the best it has. Take what is wanted once somebody misses it.
    pub fn start(gpu: &Gpu, device: String, _: Option<Mode>) -> Self {
        let shared = Arc::new(Shared::default());
        let (mine, gpu) = (shared.clone(), gpu.clone());
        thread::spawn(move || {
            let tools = Tools::new(&gpu);
            while !mine.stop.load(Ordering::Relaxed) {
                let ended = tools.as_ref().map_err(Clone::clone).and_then(|tools| mine.film(tools, &device));
                *mine.latest.lock().unwrap() = None;
                *mine.trouble.lock().unwrap() = ended.err().map(|e| say(&e));
                if !mine.stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(700));
                }
            }
        });
        Self(shared)
    }

    pub fn picture(&self) -> Option<Picture> {
        self.0.latest.lock().unwrap().clone()
    }

    /// Why there is no picture, if so.
    pub fn trouble(&self) -> Option<String> {
        self.0.trouble.lock().unwrap().clone()
    }

    pub fn modes(&self) -> Vec<Mode> {
        Vec::new()
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        // Not waited for: a camera that hangs would hold up everything.
        self.0.stop.store(true, Ordering::Relaxed);
        self.0.run.lock().unwrap().iter_mut().for_each(Run::stop);
    }
}

impl Shared {
    /// Until it should stop, or the pictures end.
    fn film(&self, tools: &Tools, device: &str) -> Result<()> {
        let ffmpeg = ffmpeg::get().ok_or_else(ffmpeg::missing)?;
        let gone = || wrong("this camera is not connected");
        let id = if device.is_empty() { devices().into_iter().next().ok_or_else(gone)?.id } else { device.to_owned() };
        let camera = v4l::open(Path::new(&id)).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => gone(),
            io::ErrorKind::PermissionDenied => wrong("you may not use this camera. Add yourself to the group \"video\", and log in again"),
            _ => e.into(),
        })?;
        let way = Way::all(&camera).into_iter().max_by_key(Way::score).ok_or_else(|| wrong("this camera makes no pictures that Umbercast knows"))?;
        let arguments = way.arguments(&camera, Path::new(&id));
        // Some drivers let only one in.
        drop(camera);
        let mut run = ffmpeg.run(&arguments, true)?;
        let mut from = run.output.take();
        *self.run.lock().unwrap() = Some(run);
        let (mut planes, mut pool) = (Planes::new(&tools.gpu, way.size, false)?, Pool::default());
        while !self.stop.load(Ordering::Relaxed) && from.as_mut().is_some_and(|from| planes.read(from)) {
            *self.latest.lock().unwrap() = Some(planes.join(tools, &mut pool)?);
            *self.trouble.lock().unwrap() = None;
        }
        let run = self.run.lock().unwrap().take();
        match run.map(|run| run.finish(PATIENCE)) {
            Some(Err(why)) if why.contains("resource busy") => Err(wrong("another program uses this camera")),
            Some(Err(why)) if why.contains("No such device") => Err(gone()),
            Some(Err(why)) => Err(wrong(why)),
            _ => Err(wrong("the camera stopped")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_that_a_camera_can_do_is_taken() {
        let way = |kind, size, fps| Way { kind, code: 0, size, rate: Some((fps, 1)) };
        let best = |all: &[Way]| all.iter().copied().max_by_key(Way::score).unwrap();
        // What a usual one offers: all of Full HD only as JPEG.
        let usual = [way("yuyv422", (640, 480), 30), way("yuyv422", (1920, 1080), 5), way("mjpeg", (1920, 1080), 30), way("mjpeg", (1280, 720), 60)];
        assert_eq!(best(&usual), usual[2]);
        let card = [way("nv12", (3840, 2160), 60), way("mjpeg", (1920, 1080), 60), way("nv12", (1920, 1080), 60), way("nv12", (1920, 1080), 120)];
        assert!(best(&card).kind == "nv12" && best(&card).size == (1920, 1080), "{:?}", best(&card));
        assert_eq!(Way { rate: None, ..usual[0] }.fps(), 30);
    }

    #[test]
    #[ignore = "needs a pretended webcam: modprobe vivid n_devs=1 node_types=0x1 input_types=0 num_inputs=1"]
    fn a_webcam_shows_what_it_films() {
        use std::process::Command;
        use std::time::Instant;
        let set = |what: &str| assert!(Command::new("v4l2-ctl").args(["-d", "/dev/video0", "-c", what]).status().unwrap().success(), "{what}");
        let all = devices();
        let one = all.iter().find(|d| d.name == "vivid").expect("there is no pretended webcam");
        assert!(one.id.starts_with("/dev/v4l/"), "{all:?}");
        assert_eq!((called("/dev/video0").as_deref(), called("/dev/video77")), (Some(one.id.as_str()), None));
        let gpu = Gpu::new().unwrap();
        let until = |what: &str, is: &dyn Fn() -> bool| {
            let begun = Instant::now();
            while !is() {
                assert!(begun.elapsed() < Duration::from_secs(60), "{what}");
                thread::sleep(Duration::from_millis(20));
            }
        };
        let near = |webcam: &Webcam, bgr: [u8; 3]| {
            webcam.picture().is_some_and(|p| {
                assert_eq!(p.size, (1920, 1080));
                // Beside the writing.
                let pixels = gpu.pixels(&p).unwrap();
                let is = &pixels[(700 * 1920 + 1500) * 4..][..3];
                is.iter().zip(bgr).all(|(a, b)| a.abs_diff(b) <= 3)
            })
        };
        // All of it in one colour. It says how it made that: as webcams do, and as television does.
        for (n, (colorspace, pattern, bgr)) in [("colorspace=2", 7, [0, 0, 255]), ("colorspace=1", 7, [0, 0, 255]), ("colorspace=1", 8, [0, 255, 0])].into_iter().enumerate() {
            set(colorspace);
            set(&format!("test_pattern={pattern}"));
            let webcam = Webcam::start(&gpu, if n == 0 { String::new() } else { one.id.clone() }, None);
            until(&format!("{colorspace} {pattern}"), &|| near(&webcam, bgr));
            assert_eq!(webcam.trouble(), None);
            if n == 0 {
                let second = Webcam::start(&gpu, one.id.clone(), None);
                until("a camera has one user", &|| second.trouble().is_some());
                assert_eq!(second.trouble().as_deref(), Some("another program uses this camera"));
                drop(second);
                set("inject_fatal_streaming_error=1");
                until("it stops", &|| webcam.trouble().is_some() && webcam.picture().is_none());
                until("it goes on", &|| near(&webcam, bgr) && webcam.trouble().is_none());
            }
        }
        // Pulled out. It is not back before its driver is loaded again.
        let webcam = Webcam::start(&gpu, one.id.clone(), None);
        until("it is there", &|| webcam.picture().is_some());
        set("disconnect=1");
        until("it is gone", &|| webcam.trouble().is_some());
        println!("pulled out: {:?}", webcam.trouble());
        let away = Webcam::start(&gpu, "/dev/v4l/by-id/none".into(), None);
        until("why", &|| away.trouble().is_some());
        assert_eq!(away.trouble().as_deref(), Some("this camera is not connected"));
    }
}
