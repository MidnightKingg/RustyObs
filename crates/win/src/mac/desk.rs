//! What there is to capture: the displays and the windows, as macOS lists them. What the windows of other programs are
//! called it only says once the user lets Umbercast record the screen.

use std::ffi::c_void;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Once, OnceLock};

use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSColor, NSRunningApplication, NSScreen, NSView, NSWindow, NSWindowSharingType, NSWorkspace};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFUUID, CGRect};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsActive, CGDisplayMode, CGGetActiveDisplayList, CGMainDisplayID, CGPreflightScreenCaptureAccess, CGRectMakeWithDictionaryRepresentation, CGRequestScreenCaptureAccess, CGWindowListCopyWindowInfo,
    CGWindowListCreateDescriptionFromArray, CGWindowListOption, kCGWindowBounds, kCGWindowLayer, kCGWindowName, kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};
use objc2_foundation::{NSProcessInfo, NSString};
use umbercast_core::project::Size;

use crate::kit::tidy;
use crate::open::fills;
pub use crate::open::{Begin, Display, Window, begin, copy_secret, find_window, only_one};

/// What the app is called for macOS, as in `Info.plist`.
const APP: &str = "io.github.midnightkingg.Umbercast";

#[link(name = "ColorSync", kind = "framework")]
unsafe extern "C-unwind" {
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> Option<std::ptr::NonNull<CFUUID>>;
}

/// `macOS 15.7 (aarch64)`
pub fn system() -> String {
    let now = NSProcessInfo::processInfo().operatingSystemVersion();
    format!("macOS {}.{}.{} ({})", now.majorVersion, now.minorVersion, now.patchVersion, std::env::consts::ARCH)
}

/// Whether the user lets Umbercast record the screen. The first time, macOS asks them.
pub(crate) fn may_look() -> bool {
    static ASKED: Once = Once::new();
    let may = CGPreflightScreenCaptureAccess();
    if !may {
        ASKED.call_once(|| _ = CGRequestScreenCaptureAccess());
    }
    may
}

/// How many pixels a display has.
fn pixels(display: u32) -> Option<Size> {
    let mode = CGDisplayCopyDisplayMode(display)?;
    Some((CGDisplayMode::pixel_width(Some(&mode)) as u32, CGDisplayMode::pixel_height(Some(&mode)) as u32))
}

fn active() -> Vec<u32> {
    let (mut all, mut many) = ([0; 32], 0);
    unsafe { CGGetActiveDisplayList(all.len() as u32, all.as_mut_ptr(), &mut many) };
    all[..many as usize].to_vec()
}

/// The displays, the primary one first.
pub fn displays() -> Vec<Display> {
    tidy(find_displays)
}

fn find_displays() -> Vec<Display> {
    // Their names are only told to the thread that has the windows, which is the one that shows them.
    let screens = MainThreadMarker::new().map(|here| NSScreen::screens(here).to_vec()).unwrap_or_default();
    let named = |display: u32| screens.iter().find(|s| s.CGDirectDisplayID() == display).map(|s| format!(": {}", s.localizedName())).unwrap_or_default();
    let one = |(display, n): (u32, usize)| {
        let size = pixels(display)?;
        // The same each time it is connected, which its number is not.
        let known = unsafe { CGDisplayCreateUUIDFromDisplayID(display).map(|id| CFRetained::from_raw(id)) }?;
        let device = CFUUID::new_string(None, Some(&known))?.to_string();
        Some(Display { handle: display as isize, label: format!("Display {n}{} ({}×{})", named(display), size.0, size.1), device, size, primary: display == CGMainDisplayID() })
    };
    let mut all: Vec<Display> = active().into_iter().zip(1..).filter_map(one).collect();
    all.sort_by_key(|d| !d.primary);
    all
}

/// The display that another program calls so, or the primary one for nothing.
pub fn display_called(name: &str) -> Option<String> {
    displays().into_iter().find(|d| name.is_empty() || d.device == name).map(|d| d.device)
}

/// What macOS tells of a window. Places and sizes are in points, of which a display has as many as pixels, or half.
struct Seen {
    number: u32,
    process: u32,
    /// Of its program.
    owner: String,
    title: String,
    /// 0 is that of usual windows; menus, the Dock and the like have others.
    layer: i64,
    at: CGRect,
}

fn list(which: CGWindowListOption) -> Vec<Seen> {
    CGWindowListCopyWindowInfo(which, 0).map(read).unwrap_or_default()
}

fn read(all: CFRetained<CFArray>) -> Vec<Seen> {
    let read = |about: &CFDictionary<CFString, CFType>| {
        let number = |key: &CFString| about.get(key)?.downcast::<CFNumber>().ok()?.as_i64();
        let text = |key: &CFString| Some(about.get(key)?.downcast::<CFString>().ok()?.to_string());
        let mut at = CGRect::default();
        unsafe {
            CGRectMakeWithDictionaryRepresentation(about.get(kCGWindowBounds)?.downcast_ref::<CFDictionary>(), &mut at);
            Some(Seen {
                number: number(kCGWindowNumber)? as u32,
                process: number(kCGWindowOwnerPID)? as u32,
                owner: text(kCGWindowOwnerName).unwrap_or_default(),
                title: text(kCGWindowName).unwrap_or_default(),
                layer: number(kCGWindowLayer)?,
                at,
            })
        }
    };
    // It is a list of such tables: https://developer.apple.com/documentation/coregraphics/cgwindowlistcopywindowinfo(_:_:)
    let all = unsafe { all.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    all.iter().filter_map(|about| read(&about)).collect()
}

fn seen(window: isize) -> Option<Seen> {
    // It takes a list of numbers that are where others have pointers. Also those that are minimized are told of.
    let mut one = [ptr::without_provenance::<c_void>(usize::try_from(window).ok()?)];
    let about = || unsafe { CGWindowListCreateDescriptionFromArray(Some(&*CFArray::new(None, one.as_mut_ptr(), 1, ptr::null())?)) }.map(read);
    tidy(about)?.pop()
}

impl Seen {
    /// Nothing if it is one of Umbercast, or none that a user would call a window.
    fn window(self, may_look: bool) -> Option<Window> {
        if self.layer != 0 || self.process == std::process::id() {
            return None;
        }
        let title = if may_look { self.title } else { self.owner.clone() };
        // Programs that have no icon in the Dock keep windows that nobody ever sees.
        let usual = || NSRunningApplication::runningApplicationWithProcessIdentifier(self.process as i32).is_some_and(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular);
        let shown = !title.is_empty() && tidy(usual);
        shown.then(|| Window { handle: self.number as isize, program: program(self.process).unwrap_or(self.owner), title })
    }

    /// The display that most of it is on, and how many pixels the window has there.
    fn on(&self) -> Option<(u32, Size)> {
        let (x, y) = (self.at.origin.x + self.at.size.width / 2.0, self.at.origin.y + self.at.size.height / 2.0);
        let has = |display: &u32| {
            let place = CGDisplayBounds(*display);
            (place.origin.x..place.origin.x + place.size.width).contains(&x) && (place.origin.y..place.origin.y + place.size.height).contains(&y)
        };
        let display = active().into_iter().find(has).unwrap_or_else(|| CGMainDisplayID());
        let scale = f64::from(pixels(display)?.0) / CGDisplayBounds(display).size.width;
        let size = |points: f64| ((points * scale).round() as u32).max(1);
        Some((display, (size(self.at.size.width), size(self.at.size.height))))
    }
}

/// The windows that are open, the topmost first. Not Umbercast' own.
pub fn windows() -> Vec<Window> {
    tidy(find_windows)
}

fn find_windows() -> Vec<Window> {
    let mut all = list(CGWindowListOption::OptionOnScreenOnly);
    // Those that are minimized, and those that fill a display while the user is at another.
    for other in list(CGWindowListOption::OptionAll) {
        if !all.iter().any(|w| w.number == other.number) {
            all.push(other);
        }
    }
    let may_look = CGPreflightScreenCaptureAccess();
    all.into_iter().filter_map(|w| w.window(may_look)).collect()
}

/// How large a window is that is there now.
pub fn window_size(program: &str, title: &str) -> Option<Size> {
    pixels_of(find_window(&windows(), program, title)?)
}

pub(crate) fn pixels_of(window: isize) -> Option<Size> {
    seen(window)?.on().map(|(_, size)| size)
}

/// How large a display is, if it is still there.
pub(crate) fn pixels_on(display: isize) -> Option<Size> {
    u32::try_from(display).ok().filter(|d| CGDisplayIsActive(*d)).and_then(pixels)
}

pub fn window_is_there(handle: isize) -> bool {
    seen(handle).is_some()
}

fn front() -> Option<Seen> {
    tidy(|| list(CGWindowListOption::OptionOnScreenOnly)).into_iter().find(|w| w.layer == 0)
}

/// The title of the window that the user works with. Nothing if that is Umbercast, or if there is none.
pub fn in_front() -> Option<String> {
    front().filter(|w| w.process != std::process::id()).map(|w| w.title)
}

/// The window that the user works with, unless it is one of Umbercast or of macOS itself.
pub fn front_window() -> Option<isize> {
    front()?.window(CGPreflightScreenCaptureAccess()).filter(|w| w.program != "Finder").map(|w| w.handle)
}

/// Gives a window of ours the keyboard back, which a page in it had. macOS does that by itself with a click.
pub fn take_keyboard(_: isize) {}

/// The window that the user works with, if that is a game which fills its display.
///
/// shortcut: on a MacBook with a camera in its display, a game that stays below that does not fill it. Count from the edge
/// of the safe area once somebody misses it: then they choose the game by its window.
pub fn game_in_front() -> Option<isize> {
    let front = front()?;
    let whole = |r: CGRect| ([r.origin.x as i32, r.origin.y as i32], (r.size.width as u32, r.size.height as u32));
    let ((at, size), (corner, display)) = (whole(front.at), whole(CGDisplayBounds(front.on()?.0)));
    front.window(CGPreflightScreenCaptureAccess()).filter(|w| fills(at, size, corner, display) && is_game(&w.program)).map(|w| w.handle)
}

/// Programs that also fill displays, and are no games. What is in them is nobody's business.
const NO_GAMES: [&str; 43] = [
    // Of macOS.
    "finder", "preview", "photos", "quicktime player", "facetime", "messages", "mail", "notes", "calendar", "maps", "system settings", "terminal", "screen sharing", "pages", "numbers", "keynote",
    // Browsers.
    "safari", "google chrome", "firefox", "microsoft edge", "opera", "brave browser", "vivaldi", "arc", "zen",
    // Videos and music.
    "vlc", "iina", "tv", "music", "spotify", "plex",
    // Chats and calls.
    "discord", "slack", "msteams", "zoom.us", "telegram", "whatsapp",
    // Work.
    "code", "xcode", "iterm2",
    // Shops for games, and programs that record.
    "steam_osx", "steam helper", "obs",
];

fn is_game(program: &str) -> bool {
    !NO_GAMES.contains(&program.to_lowercase().as_str())
}

/// The file name of the program of a process.
pub(crate) fn program(process: u32) -> Option<String> {
    let mut path = [0u8; 4096];
    let long = unsafe { libc::proc_pidpath(process as i32, path.as_mut_ptr().cast(), path.len() as u32) };
    let path = String::from_utf8_lossy(path.get(..usize::try_from(long).ok()?)?).into_owned();
    Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned())
}

/// The window that a view of ours is in. Only the thread that has the windows may ask.
fn window_of(view: isize) -> Option<Retained<NSWindow>> {
    MainThreadMarker::new()?;
    // It is the view of a window that this program has, and keeps for as long as it uses the number.
    unsafe { (view as *const NSView).as_ref() }?.window()
}

/// Gives the title bar of a window the colours of what is below it. Its letters are black or white, as macOS has them.
pub fn dress(handle: isize, bar: [u8; 3], _: [u8; 3], dark: bool) {
    let Some(window) = window_of(handle) else { return };
    let [r, g, b] = bar.map(|c| f64::from(c) / 255.0);
    window.setTitlebarAppearsTransparent(true);
    window.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0)));
    let look = unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
    window.setAppearance(NSAppearance::appearanceNamed(look).as_deref());
}

/// Whether the user wants things to move in windows: the System Settings, Accessibility, Reduce motion.
pub fn animations() -> bool {
    !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// The program whose windows are not in our own captures, by the number of its process. 0 is none.
pub(crate) static HIDDEN: AtomicU32 = AtomicU32::new(0);

/// Leaves the windows of Umbercast out of what is captured, or no longer does. From macOS 15.4 on, other programs that capture
/// take no notice of it, and nothing can be done about that: <https://developer.apple.com/forums/thread/792152>. So our own
/// captures leave all of Umbercast out.
pub fn hide_from_capture(handle: isize, hide: bool) {
    HIDDEN.store(if hide { std::process::id() } else { 0 }, Ordering::Relaxed);
    if let Some(window) = window_of(handle) {
        window.setSharingType(if hide { NSWindowSharingType::None } else { NSWindowSharingType::ReadOnly });
    }
}

/// Has `ask` called when the user quits Umbercast in its menu or in the Dock, or ends their session. It says whether it may
/// end at once.
pub fn on_quit(ask: impl Fn() -> bool + Send + Sync + 'static) {
    static ASK: OnceLock<Box<dyn Fn() -> bool + Send + Sync>> = OnceLock::new();
    extern "C-unwind" fn may_end(_: &AnyObject, _: Sel, _: &AnyObject) -> usize {
        // `NSApplicationTerminateReply`: 0 is no.
        usize::from(ASK.get().is_none_or(|ask| ask()))
    }
    let Some(app) = MainThreadMarker::new().map(NSApplication::sharedApplication) else { return };
    let Some(delegate) = app.delegate() else { return };
    _ = ASK.set(Box::new(ask));
    // winit has a delegate of its own, bears no other, and does not answer this question. So that one learns it.
    let class = AsRef::<AnyObject>::as_ref(&*delegate).class();
    unsafe {
        let answer = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize, Imp>(may_end);
        class_addMethod(ptr::from_ref(class).cast_mut(), sel!(applicationShouldTerminate:), answer, c"Q@:@".as_ptr());
    }
    // macOS notes which questions it answers when it is set.
    app.setDelegate(Some(&delegate));
}

/// Brings the Umbercast that runs already to the front, whatever its window is called.
pub fn bring_up(_: &str) {
    for other in NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(APP)) {
        if other.processIdentifier() as u32 != std::process::id() {
            other.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn a_browser_is_no_game() {
        assert!(is_game("Hades") && !is_game("Discord") && !is_game("Safari"));
    }

    #[test]
    fn a_process_has_a_program() {
        assert_eq!(program(std::process::id()), std::env::current_exe().unwrap().file_name().map(|n| n.to_string_lossy().into_owned()));
        assert_eq!(program(u32::MAX), None);
    }

    #[test]
    #[ignore = "opens a window: run it on a Mac of its own"]
    fn displays_and_windows_are_found() {
        let displays = displays();
        assert!(displays[0].primary && displays[0].size.0 > 0 && displays[0].label.contains('×') && displays[0].device.len() == 36, "{displays:?}");
        assert_eq!((pixels_on(displays[0].handle), pixels_on(77)), (Some(displays[0].size), None));
        assert_eq!(display_called(&displays[0].device), display_called(""));
        let file = std::env::temp_dir().join(format!("umbercast-window-{}.txt", std::process::id()));
        std::fs::write(&file, "A window of a test").unwrap();
        let name = file.file_name().unwrap().to_str().unwrap();
        assert!(Command::new("open").args(["-n", "-a", "TextEdit"]).arg(&file).status().unwrap().success());
        let until = Instant::now() + Duration::from_secs(20);
        let window = loop {
            match windows().into_iter().find(|w| w.program == "TextEdit" && w.title.contains(name.trim_end_matches(".txt"))) {
                Some(window) => break window,
                None => assert!(Instant::now() < until, "{:?}", windows()),
            }
            thread::sleep(Duration::from_millis(50));
        };
        assert!(window_is_there(window.handle) && !window_is_there(-1) && !window_is_there(0x7FFF_FFFF));
        // It gets larger while it opens.
        while window_size("TextEdit", &window.title).is_none_or(|s| s.0 <= 200) {
            assert!(Instant::now() < until, "{:?}", window_size("TextEdit", &window.title));
            thread::sleep(Duration::from_millis(50));
        }
        while front_window() != Some(window.handle) {
            assert!(Instant::now() < until, "{:?}", in_front());
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!((in_front(), game_in_front()), (Some(window.title), None));
        let process = seen(window.handle).unwrap().process;
        assert!(Command::new("kill").arg(process.to_string()).status().unwrap().success());
        while window_is_there(window.handle) {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(50));
        }
        std::fs::remove_file(file).unwrap();
    }
}
