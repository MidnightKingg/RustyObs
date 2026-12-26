//! The virtual camera: tells Windows of the library that other programs load, and gives it the pictures.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

pub use rustyobs_camera::NAME;
use rustyobs_camera::memory::{PLACE, Writer};
pub use rustyobs_camera::memory::{Reader, fitted};
use rustyobs_camera::{FILE, ID};
use rusty_core::project::Size;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::Media::MediaFoundation::CLSID_VideoInputDeviceCategory;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW};
use windows::core::{GUID, PCWSTR, Result};

use crate::compose::Nv12;
use crate::encode::{long, read};
use crate::gpu::Gpu;
use crate::{narrow, say, wide};

/// Where Windows looks for what programs of this user can load: nothing here needs an administrator.
const CLASSES: &str = "Software\\Classes\\CLSID";

fn braced(id: &GUID) -> String {
    format!("{{{id:?}}}")
}

/// The keys of the library itself, and of the camera in the list of all cameras.
fn places(root: &str) -> [String; 2] {
    let id = braced(&ID);
    [format!("{root}\\{id}"), format!("{root}\\{}\\Instance\\{id}", braced(&CLSID_VideoInputDeviceCategory))]
}

fn set(key: &str, name: &str, value: &str) -> Result<()> {
    let value = wide(value);
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(wide(key).as_ptr()), PCWSTR(wide(name).as_ptr()), REG_SZ.0, Some(value.as_ptr().cast()), value.len() as u32 * 2) }.ok()
}

fn get(key: &str, name: &str) -> Option<String> {
    let mut value = [0u16; 1024];
    let mut long = size_of_val(&value) as u32;
    let done = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(wide(key).as_ptr()), PCWSTR(wide(name).as_ptr()), RRF_RT_REG_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut long)) };
    done.is_ok().then(|| narrow(&value))
}

fn is_told(root: &str, file: &Path) -> bool {
    let [class, instance] = places(root);
    let is = |value: Option<String>, wanted: &str| value.is_some_and(|v| v == wanted);
    is(get(&format!("{class}\\InprocServer32"), ""), &file.to_string_lossy()) && is(get(&instance, "CLSID"), &braced(&ID)) && is(get(&instance, "FriendlyName"), NAME)
}

fn tell(root: &str, file: &Path) -> Result<()> {
    let [class, instance] = places(root);
    let server = format!("{class}\\InprocServer32");
    set(&class, "", NAME)?;
    set(&server, "", &file.to_string_lossy())?;
    set(&server, "ThreadingModel", "Both")?;
    set(&instance, "FriendlyName", NAME)?;
    set(&instance, "CLSID", &braced(&ID))
}

fn forget(root: &str) -> Result<()> {
    let gone = |error: WIN32_ERROR| if error == ERROR_FILE_NOT_FOUND { Ok(()) } else { error.ok() };
    // Out of the list first: what is in it should always be there.
    let [class, instance] = places(root);
    [instance, class].iter().try_for_each(|key| gone(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide(key).as_ptr())) }))
}

fn library() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name(FILE)).filter(|file| file.is_file())
}

/// Whether other programs can find the camera.
pub fn installed() -> bool {
    library().is_some_and(|file| is_told(CLASSES, &file))
}

/// Takes the camera out of Windows again.
pub fn remove() -> Result<()> {
    forget(CLASSES)
}

/// The camera, for as long as it is on.
pub struct Camera {
    pictures: Option<SyncSender<(Arc<Nv12>, Size, u32)>>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Camera {
    /// It can be turned on again at once: the one before has to be done with its memory.
    fn drop(&mut self) {
        self.pictures = None;
        _ = self.worker.take().map(JoinHandle::join);
    }
}

impl Camera {
    /// Makes sure that other programs find it, and turns it on. Says whether it is new to them.
    pub fn start(gpu: &Gpu) -> std::result::Result<(Self, bool), String> {
        let file = library().ok_or_else(|| format!("The virtual camera cannot start: {FILE} is missing beside RustyObs."))?;
        let new = !is_told(CLASSES, &file);
        if new {
            tell(CLASSES, &file).map_err(|e| format!("The virtual camera cannot be added to Windows: {}.", say(&e)))?;
        }
        Ok((Self::open(gpu, PLACE)?, new))
    }

    /// Turns it on at another place in memory, for tests.
    pub fn open(gpu: &Gpu, place: &str) -> std::result::Result<Self, String> {
        let writer = Writer::start(place).map_err(|e| format!("The virtual camera cannot start: {}.", say(&e)))?;
        let (pictures, todo) = sync_channel::<(Arc<Nv12>, Size, u32)>(1);
        let gpu = gpu.clone();
        // Reading it back waits for the graphics card, which the stage should not do.
        let worker = thread::spawn(move || {
            let mut bytes = Vec::new();
            for (picture, size, fps) in todo {
                bytes.resize(long(size), 0);
                if read(&gpu, &picture, size.0, &mut bytes).is_ok() {
                    writer.give(size, fps, &bytes);
                }
            }
        });
        Ok(Self { pictures: Some(pictures), worker: Some(worker) })
    }

    /// Hands on a picture of this size, unless there are still others to do.
    pub fn give(&self, picture: Arc<Nv12>, size: Size, fps: u32) {
        _ = self.pictures.as_ref().map(|to| to.try_send((picture, size, fps)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::{Composer, Fill};
    use rusty_core::geometry::{Rect, Turned};
    use std::time::{Duration, Instant};

    #[test]
    fn windows_learns_of_the_camera_and_forgets_it() {
        let root = format!("Software\\RustyObs-Test-{}", std::process::id());
        let (old, new) = (Path::new("C:\\Old\\camera.dll"), Path::new("D:\\A folder\\camera.dll"));
        assert!(!is_told(&root, new));
        tell(&root, old).unwrap();
        assert!(is_told(&root, old) && !is_told(&root, new), "it was moved");
        tell(&root, new).unwrap();
        assert!(is_told(&root, new));
        let [class, instance] = places(&root);
        assert_eq!(get(&format!("{class}\\InprocServer32"), "ThreadingModel").as_deref(), Some("Both"));
        assert!(instance.starts_with(&format!("{root}\\{{860BB310-5D01-11D0-BD3B-00A0C911CE86}}\\Instance\\{{7D2C8F4A-")), "{instance}");
        forget(&root).unwrap();
        assert!(get(&class, "").is_none() && get(&instance, "CLSID").is_none());
        forget(&root).unwrap();
        _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide(&root).as_ptr())) };
    }

    #[test]
    fn what_is_drawn_is_what_others_read() {
        let gpu = Gpu::new().unwrap();
        let (composer, size) = (Composer::new(&gpu).unwrap(), (640, 360));
        let (canvas, picture) = (gpu.canvas(size).unwrap(), Arc::new(Nv12::new(&gpu, size).unwrap()));
        let whole = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
        composer.paint(&canvas, (1, 1), std::iter::once((Fill::Color([255, 0, 0]), whole, 1.0))).unwrap();
        composer.convert(&canvas.picture, &picture).unwrap();
        let place = format!("Local\\RustyObs-Test-{}", std::process::id());
        let camera = Camera::open(&gpu, &place).unwrap();
        camera.give(picture, size, 30);
        let (mut reader, mut out, begun) = (Reader::new(&place), Vec::new(), Instant::now());
        while reader.read(&mut out) != Some(size) {
            assert!(begun.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        // Red in BT.709.
        let is = [out[0], out[640 * 360], out[640 * 360 + 1]];
        assert!(is.iter().zip([63u8, 102, 240]).all(|(a, b)| a.abs_diff(b) <= 1), "{is:?}");
        assert_eq!(reader.like(), Some((size, 30)));
    }

    /// Another program, which knows nothing of RustyObs, finds the camera in the list of Windows and records it.
    #[test]
    #[ignore = "adds the camera to Windows and takes it out again; needs FFmpeg"]
    fn ffmpeg_records_from_the_camera() {
        use std::process::Command;
        let gpu = Gpu::new().unwrap();
        let (composer, size) = (Composer::new(&gpu).unwrap(), (1280, 720));
        let whole = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
        let (camera, new) = Camera::start(&gpu).unwrap();
        assert!(new && installed());
        let ran = |args: &[&str]| Command::new("ffmpeg").args(["-hide_banner"]).args(args).output().unwrap();
        let (stop, name) = (std::sync::atomic::AtomicBool::new(false), format!("video={NAME}"));
        let done = thread::scope(|s| {
            s.spawn(|| {
                let (canvas, picture) = (gpu.canvas(size).unwrap(), Arc::new(Nv12::new(&gpu, size).unwrap()));
                composer.paint(&canvas, (1, 1), std::iter::once((Fill::Color([200, 40, 40]), whole, 1.0))).unwrap();
                composer.convert(&canvas.picture, &picture).unwrap();
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    camera.give(picture.clone(), size, 60);
                    thread::sleep(Duration::from_millis(16));
                }
            });
            thread::sleep(Duration::from_millis(300));
            let done = std::panic::catch_unwind(|| {
                let list = String::from_utf8_lossy(&ran(&["-f", "dshow", "-list_devices", "true", "-i", "dummy"]).stderr).into_owned();
                let options = String::from_utf8_lossy(&ran(&["-f", "dshow", "-list_options", "true", "-i", &name]).stderr).into_owned();
                let mut takes = Vec::new();
                for how in [&["-pixel_format", "nv12", "-video_size", "1280x720"][..], &["-pixel_format", "yuyv422", "-video_size", "1920x1080"], &["-pixel_format", "yuv420p", "-video_size", "640x480"], &[]] {
                    let begun = Instant::now();
                    let all = [&["-v", "error", "-f", "dshow"][..], how, &["-i", &name, "-frames:v", "60", "-f", "rawvideo", "-pix_fmt", "nv12", "-"]].concat();
                    let out = ran(&all);
                    takes.push((how, begun.elapsed(), out.stdout, String::from_utf8_lossy(&out.stderr).into_owned()));
                }
                (list, options, takes)
            });
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            done
        });
        remove().unwrap();
        assert!(!installed());
        let (list, options, takes) = done.unwrap();
        assert!(list.contains(NAME));
        assert!(options.contains("1920x1080") && options.contains("yuyv422") && options.contains("nv12"), "{options}");
        for (how, took, bytes, wrong) in takes {
            let pixels = match how.last() {
                Some(&"1920x1080") => 1920 * 1080,
                Some(&"640x480") => 640 * 480,
                _ => 1280 * 720,
            };
            println!("{how:?}: {} pictures in {took:?} {wrong}", bytes.len() / (pixels * 3 / 2));
            assert_eq!(bytes.len(), pixels * 3 / 2 * 60, "{how:?}: {wrong}");
            let (last, middle) = (&bytes[pixels * 3 / 2 * 59..], pixels / 2 + pixels / 4000);
            let color = pixels + pixels / 4;
            // The numbers of this red: in BT.709 for Full HD, and in BT.601 for all others.
            let wanted = if pixels == 1920 * 1080 { [80, 112, 198] } else { [91, 104, 198] };
            let is = [last[middle], last[color], last[color + 1]];
            assert!(is.iter().zip(wanted).all(|(a, b): (&u8, u8)| a.abs_diff(b) <= 3), "{how:?}: {is:?} and not {wanted:?}");
        }
    }
}
