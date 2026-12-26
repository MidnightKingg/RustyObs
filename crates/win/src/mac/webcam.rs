//! Webcams and capture cards, through AVFoundation. macOS makes of their pictures what is drawn here, in the memory of the
//! graphics card, and lets several programs use the same camera.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceFormat, AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeContinuityCamera, AVCaptureDeviceTypeExternal,
    AVCaptureInput, AVCaptureOutput, AVCaptureSession, AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::{CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use umbercast_core::project::Size;

use super::capture;
use super::kit::{self, said, tidy};
use crate::gpu::{Gpu, Picture};
use crate::{Result, say, wrong};

/// How long the first picture may take, and any after it.
const FIRST: Duration = Duration::from_secs(10);
const NEXT: Duration = Duration::from_secs(5);
const BEAT: Duration = Duration::from_millis(50);

#[derive(Clone, Debug)]
pub struct Device {
    /// Stays the same when it is plugged in again.
    pub id: String,
    pub name: String,
}

/// Those that are built in come first.
fn found() -> Vec<Retained<AVCaptureDevice>> {
    unsafe {
        let kinds = NSArray::from_slice(&[AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal, AVCaptureDeviceTypeContinuityCamera]);
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(&kinds, AVMediaTypeVideo, AVCaptureDevicePosition::Unspecified).devices().to_vec()
    }
}

pub fn devices() -> Vec<Device> {
    tidy(|| found().iter().map(|d| unsafe { Device { id: d.uniqueID().to_string(), name: d.localizedName().to_string() } }).collect())
}

/// The camera that other programs call so: all of them use the name that macOS gives it.
pub fn called(what: &str) -> Option<String> {
    devices().into_iter().map(|d| d.id).find(|id| id == what)
}

/// The best is smooth first, then large, up to 1080p.
fn score((wide, high): Size, fps: f64) -> impl Ord {
    (fps >= 24.0, wide.min(1920) * high.min(1080), high <= 1080, fps.min(60.0) as u32)
}

/// The best that a camera can do, and how long each picture then takes.
fn best(camera: &AVCaptureDevice) -> Option<(Retained<AVCaptureDeviceFormat>, CMTime)> {
    let ways = unsafe { camera.formats() }.to_vec().into_iter().flat_map(|format| unsafe {
        let size = CMVideoFormatDescriptionGetDimensions(&format.formatDescription());
        let size = (size.width as u32, size.height as u32);
        format.videoSupportedFrameRateRanges().to_vec().into_iter().map(move |rates| (format.clone(), size, rates))
    });
    let (format, _, rates) = ways.max_by_key(|(_, size, rates)| score(*size, unsafe { rates.maxFrameRate() }))?;
    let (least, most) = unsafe { (rates.minFrameRate(), rates.maxFrameRate()) };
    // Only what it says that it can do: macOS ends a program that asks for anything else.
    Some((format, if (least..most).contains(&60.0) { kit::time(1, 60) } else { unsafe { rates.minFrameDuration() } }))
}

/// Whether the user lets Umbercast use cameras. The first time, macOS asks them.
fn may_see() -> Result<()> {
    static ASKED: Once = Once::new();
    match kit::may_use(unsafe { AVMediaTypeVideo }, &ASKED) {
        Some(true) => Ok(()),
        None => Err(wrong("macOS asks you whether Umbercast may use the camera")),
        Some(false) => Err(wrong("macOS does not let Umbercast use cameras. Allow it in the System Settings under Privacy & Security > Camera")),
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<Picture>>,
    count: AtomicU64,
    trouble: Mutex<Option<String>>,
}

define_class!(
    // `NSObject` asks nothing of those that are made of it, and `Eye` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = (Gpu, Arc<Shared>)]
    struct Eye;

    unsafe impl NSObjectProtocol for Eye {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Eye {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn came(&self, _: &AVCaptureOutput, buffer: &CMSampleBuffer, _: &AVCaptureConnection) {
            let (gpu, shared) = self.ivars();
            if let Some(picture) = capture::picture(gpu, buffer, true) {
                *shared.latest.lock().unwrap() = Some(picture);
                shared.count.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
);

/// Films until it is dropped. If the camera goes away, waits until it is back.
pub struct Webcam(Arc<Shared>);

impl Webcam {
    /// `device`: its id, or nothing for the first.
    pub fn start(gpu: &Gpu, device: String) -> Self {
        let shared = Arc::new(Shared::default());
        let (mine, gpu) = (shared.clone(), gpu.clone());
        thread::spawn(move || {
            while !mine.stop.load(Ordering::Relaxed) {
                let ended = tidy(|| film(&mine, &gpu, &device));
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
}

impl Drop for Webcam {
    fn drop(&mut self) {
        // Not waited for: a camera that hangs would hold up everything.
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

fn gone() -> crate::Error {
    wrong("this camera is not connected")
}

fn film(shared: &Arc<Shared>, gpu: &Gpu, wanted: &str) -> Result<()> {
    let camera = found().into_iter().find(|d| wanted.is_empty() || unsafe { d.uniqueID() }.to_string() == wanted).ok_or_else(gone)?;
    may_see()?;
    let there = || if unsafe { !camera.isConnected() } { Err(gone()) } else if unsafe { camera.isSuspended() } { Err(wrong("this camera is switched off, as this Mac is closed")) } else { Ok(()) };
    there()?;
    let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&camera) }.map_err(|e| said(&e))?;
    let begin = |session: &AVCaptureSession| unsafe {
        let Some((format, every)) = best(&camera) else { return Err(wrong("this camera makes no pictures that Umbercast knows")) };
        // For as long as it is held, macOS leaves it as it is here. Otherwise it would choose again when the session starts.
        camera.lockForConfiguration().map_err(|e| said(&e))?;
        camera.setActiveFormat(&format);
        camera.setActiveVideoMinFrameDuration(every);
        session.startRunning();
        camera.unlockForConfiguration();
        Ok(())
    };
    roll(shared, gpu, &input, begin, there)
}

/// Films with this until it should stop. `there` says if it cannot any more, and why.
fn roll(shared: &Arc<Shared>, gpu: &Gpu, input: &AVCaptureInput, begin: impl FnOnce(&AVCaptureSession) -> Result<()>, there: impl Fn() -> Result<()>) -> Result<()> {
    let (session, output, queue) = unsafe { (AVCaptureSession::new(), AVCaptureVideoDataOutput::new(), DispatchQueue::new("Umbercast", None)) };
    let eye = Eye::alloc().set_ivars((gpu.clone(), shared.clone()));
    let eye: Retained<Eye> = unsafe { msg_send![super(eye), init] };
    unsafe {
        output.setVideoSettings(Some(&settings()));
        output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*eye)), Some(&queue));
        if !session.canAddInput(input) || !session.canAddOutput(&output) {
            return Err(wrong("this camera cannot be recorded"));
        }
        session.addInput(input);
        session.addOutput(&output);
    }
    let count = || shared.count.load(Ordering::Relaxed);
    let ended = begin(&session).and_then(|()| {
        let (mut last, mut since, mut patience) = (count(), Instant::now(), FIRST);
        while !shared.stop.load(Ordering::Relaxed) {
            there()?;
            if count() != last {
                (last, since, patience) = (count(), Instant::now(), NEXT);
                *shared.trouble.lock().unwrap() = None;
            } else if since.elapsed() > patience || !unsafe { session.isRunning() } {
                return Err(wrong(if patience == FIRST { "this camera gives no pictures" } else { "the camera stopped" }));
            }
            thread::sleep(BEAT);
        }
        Ok(())
    });
    unsafe {
        session.stopRunning();
        output.setSampleBufferDelegate_queue(None, None);
    }
    // A picture that was on its way is not shown after this.
    queue.exec_sync(|| {});
    ended
}

/// Pictures as they are drawn here, in memory that the graphics card can read.
fn settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    let (keys, values): ([&NSString; 2], _) = unsafe { ([kCVPixelBufferPixelFormatTypeKey.as_ref(), kCVPixelBufferMetalCompatibilityKey.as_ref()], [NSNumber::new_u32(kCVPixelFormatType_32BGRA), NSNumber::new_bool(true)]) };
    let values = values.map(|value| Retained::into_super(Retained::into_super(Retained::into_super(value))));
    NSDictionary::from_retained_objects(&keys, &values)
}

#[cfg(test)]
mod tests {
    use objc2_av_foundation::AVCaptureScreenInput;

    use super::*;
    use crate::desk;

    fn until(what: &str, is: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is() {
            assert!(Instant::now() < end, "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_best_that_a_camera_can_do_is_taken() {
        let best = |all: &[(Size, f64)]| all.iter().copied().max_by_key(|(size, fps)| score(*size, *fps)).unwrap();
        assert_eq!(best(&[((640, 480), 30.0), ((1920, 1080), 5.0), ((1920, 1080), 30.0), ((1280, 720), 60.0)]), ((1920, 1080), 30.0));
        assert_eq!(best(&[((3840, 2160), 60.0), ((1920, 1080), 59.94), ((1920, 1080), 60.0), ((640, 480), 120.0)]), ((1920, 1080), 60.0));
        assert_eq!(best(&[((1920, 1080), 10.0), ((1280, 720), 29.97)]), ((1280, 720), 29.97));
    }

    #[test]
    fn a_camera_that_is_not_there_says_so() {
        assert_eq!(called("none"), None);
        assert!(devices().iter().all(|d| !d.id.is_empty() && !d.name.is_empty()));
        let away = Webcam::start(&Gpu::new().unwrap(), "none".into());
        until("why", || away.trouble().is_some());
        assert_eq!((away.trouble().as_deref(), away.picture().is_none()), (Some("this camera is not connected"), true));
    }

    /// No Mac of the tests has a camera. macOS can film the display in the same way, so only what is said to the camera
    /// itself is left out.
    #[test]
    #[ignore = "films the display: run it on a Mac of its own"]
    fn what_is_filmed_is_shown_until_it_is_gone() {
        let (gpu, shared, display) = (Gpu::new().unwrap(), Arc::new(Shared::default()), desk::displays().remove(0));
        let (mine, its, away) = (shared.clone(), gpu.clone(), Arc::new(AtomicBool::new(false)));
        let gone_now = away.clone();
        let filming = thread::spawn(move || {
            let input = unsafe { AVCaptureScreenInput::initWithDisplayID(AVCaptureScreenInput::alloc(), display.handle as u32) }.unwrap();
            let begin = |session: &AVCaptureSession| Ok(unsafe { session.startRunning() });
            roll(&mine, &its, &input, begin, || if gone_now.load(Ordering::Relaxed) { Err(gone()) } else { Ok(()) }).map_err(|e| say(&e))
        });
        until("it films", || shared.count.load(Ordering::Relaxed) > 10);
        let picture = shared.latest.lock().unwrap().clone().unwrap();
        let all = gpu.pixels(&picture).unwrap();
        println!("{:?} of {:?}, {} pictures", picture.size, display.size, shared.count.load(Ordering::Relaxed));
        assert!(picture.size.0 > 100 && all.chunks(4).any(|p| p[..3] != all[..3]) && all.chunks(4).all(|p| p[3] == 255));
        away.store(true, Ordering::Relaxed);
        assert_eq!(filming.join().unwrap(), Err("this camera is not connected".to_owned()));
        let count = shared.count.load(Ordering::Relaxed);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(shared.count.load(Ordering::Relaxed), count, "nothing comes after the end");
    }
}
