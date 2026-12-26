//! Displays and windows. Their pictures stay on the graphics card all the way: macOS draws them into memory that Umbercast'
//! textures are made of.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::kCGColorSpaceSRGB;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{CVPixelBufferGetIOSurface, kCVPixelFormatType_32BGRA};
use objc2_foundation::NSArray;
use objc2_metal::{MTLDevice, MTLPixelFormat, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage};
use objc2_screen_capture_kit::{SCContentFilter, SCFrameStatus, SCStreamConfiguration, SCStreamFrameInfoContentRect, SCStreamFrameInfoStatus, SCStreamOutputType};
use umbercast_core::project::Size;
use wgpu::hal::{self, api::Metal};
use wgpu::{Extent3d, TextureDescriptor, TextureDimension, TextureUsages, TextureUses, TextureViewDescriptor};

use super::desk;
use super::kit::{self, Free, Stream};
use crate::gpu::{Gpu, PIXELS, Picture};
use crate::{Result, wrong};

/// The handle of what is captured.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Display(isize),
    Window(isize),
}

impl Target {
    /// How large it is now, in pixels. Nothing if it is gone.
    fn size(self) -> Option<Size> {
        match self {
            Self::Display(display) => desk::pixels_on(display),
            Self::Window(window) => desk::pixels_of(window),
        }
    }
}

/// Captures until it is dropped.
pub struct Capture {
    stream: Stream,
    target: Target,
    latest: Arc<Mutex<Option<Picture>>>,
    /// The program that is left out of it.
    hidden: u32,
}

/// shortcut: no more pictures than this in a second, whatever is recorded. Take the number that is recorded once somebody
/// wants more on a display that has them.
const FPS: i32 = 60;
/// How many pictures there can be at once: the latest one, those that are drawn just now, and the next.
const PICTURES: isize = 6;
/// How long the first picture may take.
const FIRST: Duration = Duration::from_secs(2);

impl Capture {
    /// The first picture is there when it returns, so that nothing blinks where another capture was.
    pub fn start(gpu: &Gpu, target: Target, cursor: bool) -> Result<Self> {
        kit::tidy(|| Self::open(gpu, target, cursor))
    }

    fn open(gpu: &Gpu, target: Target, cursor: bool) -> Result<Self> {
        let (all, hidden) = (kit::content()?, desk::HIDDEN.load(Ordering::Relaxed));
        let filter = unsafe {
            match target {
                Target::Display(display) => {
                    let display = all.displays().iter().find(|d| d.displayID() as isize == display).ok_or_else(|| wrong("this display is not connected"))?;
                    let without: Vec<_> = all.applications().iter().filter(|app| app.processID() as u32 == hidden).collect();
                    if hidden != 0 && without.is_empty() {
                        return Err(wrong("macOS does not leave the windows of Umbercast out of this display yet. It is tried again, unless you switch that off in the settings, under General"));
                    }
                    SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(SCContentFilter::alloc(), &display, &NSArray::from_retained_slice(&without), &NSArray::new())
                }
                Target::Window(window) => {
                    let window = all.windows().iter().find(|w| w.windowID() as isize == window).ok_or_else(|| wrong("the window is closed"))?;
                    SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
                }
            }
        };
        let size = target.size().ok_or_else(|| wrong("it is gone"))?;
        let how = settings(size, FPS, cursor);
        let latest = Arc::<Mutex<Option<Picture>>>::default();
        let (gpu, to, how) = (gpu.clone(), latest.clone(), Free(how));
        let mut follow = Follow { target, size, shape: Vec::new() };
        let first = Free((filter, how.0.clone()));
        let stream = Stream::start(&first.0.0, &first.0.1, SCStreamOutputType::Screen, move |stream, buffer| {
            let how = &how;
            let Some(shape) = shape(buffer) else { return };
            if let Some(picture) = picture(&gpu, buffer, matches!(target, Target::Display(_))) {
                *to.lock().unwrap() = Some(picture);
            }
            if let Some(size) = follow.changed(shape) {
                fit(&how.0, size);
                unsafe { stream.updateConfiguration_completionHandler(&how.0, None) };
            }
        })?;
        let this = Self { stream, target, latest, hidden };
        let until = Instant::now() + FIRST;
        while this.latest.lock().unwrap().is_none() {
            if this.stream.ended() || Instant::now() > until {
                return Err(wrong(if let Target::Window(_) = target { "macOS shows no picture of this window. It may be minimized" } else { "macOS shows no picture of this display" }));
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(this)
    }

    /// The latest picture, once there is one.
    pub fn picture(&self) -> Option<Picture> {
        self.latest.lock().unwrap().clone()
    }

    /// Why there is no picture, if so.
    pub fn trouble(&self) -> Option<String> {
        None
    }

    /// Whether the desktop asks the user what is captured.
    pub fn asks(&self) -> bool {
        false
    }

    /// Has it ask them again.
    pub fn ask_again(&mut self) {}

    /// The window was closed, the display is gone, or something else is to be left out from now on.
    pub fn ended(&self) -> bool {
        self.stream.ended() || self.target.size().is_none() || self.hidden != desk::HIDDEN.load(Ordering::Relaxed)
    }
}

/// How pictures are to come.
pub(crate) fn settings(size: Size, fps: i32, cursor: bool) -> Retained<SCStreamConfiguration> {
    let how = unsafe { SCStreamConfiguration::new() };
    unsafe {
        how.setPixelFormat(kCVPixelFormatType_32BGRA);
        how.setColorSpaceName(kCGColorSpaceSRGB);
        how.setMinimumFrameInterval(kit::time(1, fps));
        how.setQueueDepth(PICTURES);
        how.setShowsCursor(cursor);
        how.setIgnoreShadowsSingleWindow(true);
    }
    fit(&how, size);
    how
}

fn fit(how: &SCStreamConfiguration, size: Size) {
    unsafe {
        how.setWidth(size.0 as usize);
        how.setHeight(size.1 as usize);
    }
}

/// Notices when what is captured has another size.
struct Follow {
    target: Target,
    size: Size,
    /// Where in the last picture it was, as macOS wrote it.
    shape: Vec<i64>,
}

impl Follow {
    fn changed(&mut self, shape: Vec<i64>) -> Option<Size> {
        // Only looked up when it can be: that takes longer than a picture has.
        if std::mem::replace(&mut self.shape, shape) == self.shape {
            return None;
        }
        let now = self.target.size().filter(|now| *now != self.size)?;
        self.size = now;
        Some(now)
    }
}

/// Where in a new picture the window or display is. Nothing if nothing has changed since the last one.
pub(crate) fn shape(buffer: &CMSampleBuffer) -> Option<Vec<i64>> {
    // A list of tables, one for each picture in the buffer, which is one.
    let about = unsafe { buffer.sample_attachments_array(false)?.cast_unchecked::<CFDictionary<CFString, CFType>>().get(0) }?;
    let status = unsafe { about.get(SCStreamFrameInfoStatus.as_ref()) }?.downcast::<CFNumber>().ok()?.as_i64()?;
    if status != SCFrameStatus::Complete.0 as i64 {
        return None;
    }
    let place = unsafe { about.get(SCStreamFrameInfoContentRect.as_ref()) }.and_then(|p| p.downcast::<CFDictionary>().ok());
    let Some(place) = place else { return Some(Vec::new()) };
    let place = unsafe { place.cast_unchecked::<CFString, CFType>() };
    let number = |key: &str| Some((place.get(&CFString::from_str(key))?.downcast::<CFNumber>().ok()?.as_f64()? * 8.0) as i64);
    Some(["X", "Y", "Width", "Height"].iter().filter_map(|key| number(key)).collect())
}

/// The picture in a buffer, which is kept for as long as somebody has the picture.
pub(crate) fn picture(gpu: &Gpu, buffer: &CMSampleBuffer, opaque: bool) -> Option<Picture> {
    let image = unsafe { buffer.image_buffer() }?;
    let surface = CVPixelBufferGetIOSurface(Some(&image))?;
    let size = (surface.width() as u32, surface.height() as u32);
    let device = unsafe { gpu.device().as_hal::<Metal>() }?;
    let about = unsafe { MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(MTLPixelFormat::BGRA8Unorm, size.0 as usize, size.1 as usize, false) };
    about.setUsage(MTLTextureUsage::ShaderRead);
    let raw = device.raw_device().newTextureWithDescriptor_iosurface_plane(&about, &surface, 0)?;
    drop(device);
    let whole = hal::CopyExtent { width: size.0, height: size.1, depth: 1 };
    let kept: Free<CFRetained<_>> = Free(image);
    let raw = unsafe { hal::metal::Device::texture_from_raw(raw, PIXELS, MTLTextureType::Type2D, 1, 1, whole, Some(Box::new(move || drop(kept)))) };
    let about = TextureDescriptor {
        label: None,
        size: Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: PIXELS,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };
    let texture = unsafe { gpu.device().create_texture_from_hal::<Metal>(raw, &about, TextureUses::RESOURCE, true) };
    Some(Picture::of(texture.create_view(&TextureViewDescriptor::default()), size, opaque))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::process::{Child, Command};

    use super::*;

    fn until(what: impl Fn() -> bool, why: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < end, "{why}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// A purple window of another program that does what it is told. One that is there already would not do: macOS first asks
    /// the user whether it may be controlled.
    pub(crate) struct Other {
        pub process: Child,
        told: PathBuf,
    }

    impl Other {
        /// The numbers are a usual program, a window with a title that can be closed, minimized and sized, one that is drawn
        /// in memory, one that opens at once, and events of all kinds.
        const SCRIPT: &str = r#"
            ObjC.import("AppKit");
            function run([title, file]) {
                const app = $.NSApplication.sharedApplication;
                app.setActivationPolicy(0);
                app.finishLaunching;
                const high = $.NSScreen.mainScreen.frame.size.height;
                const w = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer($.NSMakeRect(0, 0, 300, 200), 15, 2, false);
                const place = (x, y, wide, tall) => w.setFrameDisplay($.NSMakeRect(x, high - y - tall, wide, tall), true);
                w.title = title;
                w.animationBehavior = 2;
                w.backgroundColor = $.NSColor.colorWithSRGBRedGreenBlueAlpha(160 / 255, 32 / 255, 240 / 255, 1);
                place(60, 80, 300, 200);
                w.orderFrontRegardless;
                for (let done; ; ) {
                    const e = app.nextEventMatchingMaskUntilDateInModeDequeue(4294967295, $.NSDate.dateWithTimeIntervalSinceNow(0.05), "kCFRunLoopDefaultMode", true);
                    if (!e.isNil()) app.sendEvent(e);
                    const told = $.NSString.stringWithContentsOfFileEncodingError(file, 4, null).js;
                    if (told !== done) { done = told; new Function("w", "place", told)(w, place); }
                }
            }"#;

        pub fn start(title: &str) -> Self {
            let told = std::env::temp_dir().join(format!("umbercast-told-{}.js", std::process::id()));
            let process = Command::new("osascript").args(["-l", "JavaScript", "-e", Self::SCRIPT, title]).arg(&told).spawn().unwrap();
            Self { process, told }
        }

        pub fn tell(&self, what: &str) {
            // All of it at once, as it may be read at any time.
            let new = self.told.with_extension("new");
            std::fs::write(&new, what).unwrap();
            std::fs::rename(new, &self.told).unwrap();
        }
    }

    impl Drop for Other {
        fn drop(&mut self) {
            _ = self.process.kill();
            _ = self.process.wait();
            _ = std::fs::remove_file(&self.told);
        }
    }

    /// Of a Mac that only the tests have.
    #[test]
    #[ignore = "opens a window: run it on a Mac of its own"]
    fn a_display_and_a_window_that_changes_are_captured() {
        let (gpu, display) = (Gpu::new().unwrap(), desk::displays().remove(0));
        let screen = Capture::start(&gpu, Target::Display(display.handle), true).unwrap();
        assert_eq!(screen.picture().unwrap().size, display.size);
        let all = gpu.pixels(&screen.picture().unwrap()).unwrap();
        assert!(all.chunks(4).any(|p| p[..3] != all[..3]), "a display with nothing on it");
        let title = format!("A window of a test {}", std::process::id());
        let other = Other::start(&title);
        let find = || desk::windows().into_iter().find(|w| w.title == title).map(|w| w.handle);
        until(|| find().is_some(), "it opens");
        let window = find().unwrap();
        let shown = Capture::start(&gpu, Target::Window(window), false).unwrap();
        let scale = display.size.0 / objc2_core_graphics::CGDisplayBounds(display.handle as u32).size.width as u32;
        other.tell("place(60, 80, 500, 400)");
        until(|| shown.picture().unwrap().size == (500 * scale, 400 * scale), "the first size");
        // A program that is hidden is not on the display, and what is behind it is.
        let look = || {
            let shown = Capture::start(&gpu, Target::Display(display.handle), false).unwrap();
            let all = gpu.pixels(&shown.picture().unwrap()).unwrap();
            assert!(!shown.ended());
            (shown, all[((300 * scale * display.size.0 + 300 * scale) * 4) as usize..][..4].to_vec())
        };
        let (seen, page_color) = look();
        desk::HIDDEN.store(other.process.id(), Ordering::Relaxed);
        assert!(seen.ended(), "it is captured anew");
        let (_, behind) = look();
        desk::HIDDEN.store(1, Ordering::Relaxed);
        assert!(Capture::start(&gpu, Target::Display(display.handle), false).is_err(), "it cannot be left out");
        desk::HIDDEN.store(0, Ordering::Relaxed);
        let purple = |p: &[u8]| p.iter().zip([240, 32, 160, 255]).all(|(a, b)| a.abs_diff(b) < 12);
        assert!(purple(&page_color) && !purple(&behind) && purple(&look().1), "{page_color:?} and {behind:?}");
        other.tell("place(60, 80, 700, 300)");
        until(|| shown.picture().unwrap().size == (700 * scale, 300 * scale), "the second size");
        // Its lower right part is like the rest, and nothing is left of what was there before.
        thread::sleep(Duration::from_millis(300));
        let picture = shown.picture().unwrap();
        let all = gpu.pixels(&picture).unwrap();
        let at = |x: u32, y: u32| <[u8; 4]>::try_from(&all[((y * picture.size.0 + x) * 4) as usize..][..4]).unwrap();
        assert!(purple(&at(600 * scale, 250 * scale)) && purple(&at(300 * scale, 200 * scale)), "{:?}", at(600 * scale, 250 * scale));
        assert!(!shown.ended());
        other.tell("w.miniaturize($())");
        thread::sleep(Duration::from_secs(2));
        other.tell("if (!w.isMiniaturized) throw 'it is not minimized'");
        thread::sleep(Duration::from_secs(1));
        assert!(!shown.ended(), "it is still there, only minimized");
        drop(other);
        until(|| shown.ended(), "it is closed");
        assert!(!screen.ended() && Capture::start(&gpu, Target::Window(window), false).is_err());
    }
}
