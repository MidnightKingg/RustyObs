//! The virtual camera, through v4l2loopback: a module of the kernel that hands on to other programs what one gives it.
//! It is a package of its own in every distribution, and the only way that all programs for video calls know.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use umbercast_core::project::Size;
pub use umbercast_camera::NAME;
pub use umbercast_camera::fit::fitted;
use umbercast_camera::fit::{Layout, fit, to_601};

use crate::compose::Nv12;
use crate::gpu::Gpu;
use crate::v4l::{self, GIVES, Node, ON, PACE, SET, TAKES, ask, code};
use crate::{Result, say, wrong};

/// Nothing of Umbercast stays in the system: the module is a package of its own.
pub fn installed() -> bool {
    false
}

pub fn remove() -> Result<()> {
    Ok(())
}

/// The one that is meant for Umbercast, or any that is free. One that always says it can do both was not loaded with
/// `exclusive_caps`: nobody can tell whether it is in use, and browsers do not list it.
fn find() -> Option<Node> {
    let mut free: Vec<Node> = v4l::nodes().into_iter().filter(|n| n.driver == "v4l2 loopback" && n.can & (GIVES | TAKES) == TAKES).collect();
    free.sort_by_key(|n| n.name != NAME);
    free.into_iter().next()
}

/// Why there is none although the module is loaded.
fn taken() -> String {
    if v4l::nodes().iter().any(|n| n.driver.is_empty() && n.name == NAME) {
        return "You may not use the virtual camera. Add yourself to the group \"video\", and log in again.".into();
    }
    format!("Other programs use all virtual cameras of this computer (v4l2loopback), or they were not made for programs such as Umbercast. Close those programs, and make a new one in a terminal:\nsudo modprobe -r v4l2loopback && {}", by_hand())
}

fn by_hand() -> String {
    format!("sudo modprobe v4l2loopback exclusive_caps=1 card_label=\"{NAME}\"")
}

fn is_loaded() -> bool {
    Path::new("/sys/module/v4l2loopback").exists()
}

/// A program that is for administrators, and not in everybody's PATH.
fn tool(name: &str) -> String {
    ["/usr/sbin", "/sbin", "/usr/bin"].iter().map(|folder| format!("{folder}/{name}")).find(|file| Path::new(file).exists()).unwrap_or_else(|| name.into())
}

const MODULE: [&str; 3] = ["v4l2loopback", "exclusive_caps=1", "card_label=Umbercast Virtual Camera"];

/// Has the system ask the user for a password, and then load the module. That can take as long as the user wants.
/// Nothing if it is loaded, or if there is none.
pub fn prepare() -> Option<JoinHandle<std::result::Result<(), String>>> {
    let quietly = |program: &mut Command| program.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().ok();
    let there = !is_loaded() && quietly(Command::new(tool("modinfo")).arg(MODULE[0])).is_some_and(|s| s.success());
    there.then(|| {
        thread::spawn(move || {
            let ended = quietly(Command::new("pkexec").arg(tool("modprobe")).args(MODULE));
            if ended.and_then(|e| e.code()) == Some(126) {
                return Err("The virtual camera was not added.".into());
            }
            // The system gives the user the right to it a moment later.
            for _ in 0..30 {
                if find().is_some() {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(100));
            }
            Err(if is_loaded() { taken() } else { format!("The virtual camera could not be added. Do it in a terminal, and try again:\n{}", by_hand()) })
        })
    })
}

/// The camera, for as long as it is on.
pub struct Camera {
    name: String,
    pictures: Option<SyncSender<(Arc<Nv12>, Size, u32)>>,
    worker: Option<JoinHandle<()>>,
    trouble: Arc<Mutex<Option<String>>>,
}

impl Drop for Camera {
    /// It can be turned on again at once: the one before has to let go of it.
    fn drop(&mut self) {
        self.pictures = None;
        _ = self.worker.take().map(JoinHandle::join);
    }
}

impl Camera {
    /// Turns it on. Never says that it is new to other programs: who loads the module knows.
    pub fn start(gpu: &Gpu) -> std::result::Result<(Self, bool), String> {
        let Some(node) = find() else {
            return Err(if is_loaded() {
                taken()
            } else {
                "The virtual camera needs v4l2loopback, a free part of Linux. Install the package \"v4l2loopback-dkms\" of your system (\"v4l2loopback\" on Fedora), and try again.".into()
            });
        };
        let device = v4l::open(&node.file).map_err(|e| format!("The virtual camera cannot start: {}.", say(&e.into())))?;
        Ok((Self::over(gpu, node.name, device), false))
    }

    /// Turns it on with this device, for tests.
    pub fn over(gpu: &Gpu, name: String, device: File) -> Self {
        let (pictures, todo) = sync_channel::<(Arc<Nv12>, Size, u32)>(1);
        let (gpu, trouble) = (gpu.clone(), Arc::new(Mutex::new(None)));
        let why = trouble.clone();
        // Reading it back waits for the graphics card, which the stage should not do.
        let worker = thread::spawn(move || {
            let (mut out, mut bytes) = (Loop { device, size: None, fps: 0, picture: Vec::new() }, Vec::new());
            for (picture, size, fps) in todo {
                bytes.resize(Layout::Nv12.bytes(size), 0);
                if picture.read(&gpu, &mut bytes).is_ok()
                    && let Err(e) = out.give(&mut bytes, size, fps)
                {
                    *why.lock().unwrap() = Some(format!("The virtual camera stopped: {}.", say(&e)));
                    return;
                }
            }
            // Who still looks sees nothing, and not the last picture.
            if let Some(size) = out.size {
                _ = out.give(&mut fit(&[], size, size), size, out.fps);
            }
        });
        Self { name, pictures: Some(pictures), worker: Some(worker), trouble }
    }

    /// Why it shows nothing any more, if so.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().clone()
    }

    /// What other programs call it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Hands on a picture of this size, unless there are still others to do.
    pub fn give(&self, picture: Arc<Nv12>, size: Size, fps: u32) {
        _ = self.pictures.as_ref().map(|to| to.try_send((picture, size, fps)));
    }
}

/// The side of the module that takes pictures.
struct Loop {
    device: File,
    /// As the first picture was: who looks at it already cannot get others.
    size: Option<Size>,
    fps: u32,
    picture: Vec<u8>,
}

impl Loop {
    fn give(&mut self, bytes: &mut [u8], size: Size, fps: u32) -> Result<()> {
        if self.fps != fps {
            // It is for pictures that go out, and one takes so many seconds.
            let mut pace = [0; 51];
            (pace[0], pace[3], pace[4]) = (TAKES, 1, fps);
            _ = ask(&self.device, PACE, &mut pace);
            self.fps = fps;
        }
        let to = match self.size {
            Some(size) => size,
            None => *self.size.insert(self.open(size)?),
        };
        let mut fitting;
        let picture = if to == size { bytes } else {
            fitting = fit(bytes, size, to);
            &mut fitting
        };
        to_601(to, picture);
        self.picture.resize(Layout::Yuy2.bytes(to), 0);
        Layout::Yuy2.lay(to, picture, &mut self.picture);
        Ok(self.device.write_all(&self.picture)?)
    }

    /// Says what comes, in the one kind that every program can read. Returns the size that it has to have.
    fn open(&self, (wide, high): Size) -> Result<Size> {
        let mut about = [0; 52];
        about[0] = TAKES;
        // After a gap: no half pictures, rows without gaps, and colours as those of webcams, from 16 to 235.
        about[2..14].copy_from_slice(&[wide, high, code(b"YUYV"), 1, wide * 2, wide * high * 2, 1, 0, 0, 1, 2, 0]);
        ask(&self.device, SET, &mut about)?;
        let (size, gap) = ((about[2], about[3]), about[6] != about[2] * 2);
        if about[4] != code(b"YUYV") || gap || size.0 * size.1 == 0 || size.0 % 2 + size.1 % 2 != 0 {
            return Err(wrong("the camera takes no pictures of this kind"));
        }
        // Up to version 0.13 of the module this says who gives the pictures. Later ones see that by themselves, and refuse it.
        _ = ask(&self.device, ON, &mut [TAKES]);
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::{Composer, Fill};
    use umbercast_core::geometry::{Rect, Turned};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Another program, which knows nothing of Umbercast, records from the camera.
    #[test]
    #[ignore = "needs a camera: modprobe v4l2loopback exclusive_caps=1 card_label=\"Umbercast Virtual Camera\""]
    fn ffmpeg_records_from_the_camera() {
        let gpu = Gpu::new().unwrap();
        let composer = Composer::new(&gpu).unwrap();
        let file = find().expect("there is no virtual camera").file;
        let seen = || v4l::nodes().iter().any(|n| n.name == NAME && n.can & GIVES != 0);
        assert!(!seen(), "nobody sees it while it is off");
        let (camera, _) = Camera::start(&gpu).unwrap();
        assert_eq!(camera.name(), NAME);
        let painted = |size: Size, rgb: [u8; 3]| {
            let (canvas, picture) = (gpu.canvas(size).unwrap(), Arc::new(Nv12::new(&gpu, size).unwrap()));
            let whole = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
            composer.paint(&canvas, (1, 1), std::iter::once((Fill::Color(rgb), whole, 1.0))).unwrap();
            composer.convert(&canvas.picture, &picture).unwrap();
            picture
        };
        // The numbers of these colours in BT.601. The second comes in another size, and gets black beside it.
        for (size, rgb, middle, corner) in [((1280, 720), [200, 40, 40], [91, 104, 198], [91, 104, 198]), ((720, 720), [40, 40, 200], [64, 198, 117], [16, 128, 128])] {
            let (stop, picture) = (AtomicBool::new(false), painted(size, rgb));
            let last = thread::scope(|s| {
                s.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        camera.give(picture.clone(), size, 30);
                        thread::sleep(Duration::from_millis(33));
                    }
                });
                thread::sleep(Duration::from_secs(2));
                assert!(seen(), "others see it while it is on");
                assert!(crate::webcam::devices().iter().all(|d| d.name != NAME), "it is no webcam for Umbercast itself");
                assert!(find().is_none() && camera.trouble().is_none());
                let out = Command::new("ffmpeg").args(["-v", "error", "-f", "v4l2", "-i"]).arg(&file).args(["-frames:v", "20", "-f", "rawvideo", "-pix_fmt", "yuyv422", "-"]).output();
                stop.store(true, Ordering::Relaxed);
                let out = out.unwrap();
                assert_eq!(out.stdout.len(), 1280 * 720 * 2 * 20, "{}", String::from_utf8_lossy(&out.stderr));
                out.stdout[1280 * 720 * 2 * 19..].to_vec()
            });
            for (at, wanted) in [((360 * 1280 + 640) * 2, middle), ((360 * 1280 + 20) * 2, corner)] {
                let is = [last[at], last[at + 1], last[at + 3]];
                assert!(is.iter().zip(wanted).all(|(a, b): (&u8, u8)| a.abs_diff(b) <= 3), "{size:?}: {is:?} and not {wanted:?}");
            }
        }
        drop(camera);
        assert!(!seen() && find().is_some(), "it is off again");
    }
}
