//! The engine of web pages: WebKit, as macOS has it for Safari. It runs what pages do in processes of its own, which it locks
//! up, and only the thread that has the windows may speak to it.
//!
//! A page that is a picture is in a window below the picture of the desktop, where nobody sees it. macOS draws it there like
//! any other, and gives us its pictures without asking the user, as the window is our own.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSBackingStoreType, NSColor, NSColorSpace, NSEvent, NSEventModifierFlags, NSEventType, NSModalResponse, NSModalResponseOK, NSOpenPanel, NSScreen, NSTextField, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowOcclusionState, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize, Type};
use objc2_core_graphics::{CGEvent, CGPath, CGScrollEventUnit, CGWindowLevelForKey, CGWindowLevelKey};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{
    NSArray, NSDate, NSDictionary, NSError, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieExpires, NSHTTPCookieName, NSHTTPCookiePath, NSHTTPCookieSameSiteLax, NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteStrict, NSHTTPCookieSecure, NSHTTPCookieValue, NSNumber, NSPoint, NSProcessInfo, NSRange,
    NSRect, NSString, NSTimer, NSURL, NSURLErrorCancelled, NSURLErrorDomain, NSURLRequest, NSUserDefaults, ns_string,
};
use objc2_quartz_core::CAShapeLayer;
use objc2_screen_capture_kit::{SCContentFilter, SCStreamOutputType};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKFrameInfo, WKInactiveSchedulingPolicy, WKMediaCaptureType, WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy, WKOpenPanelParameters, WKPermissionDecision, WKSecurityOrigin,
    WKUIDelegate, WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use umbercast_core::project::Size;

use super::capture;
use super::kit::{self, Free, Stream, tidy};
use crate::gpu::{Gpu, Picture};
use crate::page::{Ask, Begin, Cookie, Opening, Tell, may_go, readable};
use crate::site::{Place, Touch, dressed};
use crate::{Result, say, wrong};

/// How often it is looked whether pages still answer, and what they keep.
const LOOK: f64 = 2.0;
/// A page that did not answer for so many times has stopped working. One that is busy needs a while.
const SILENT: u32 = 6;
/// How soon pictures begin again once macOS has ended them.
const REST: Duration = Duration::from_millis(500);
/// A cookie of our own, for no page: without it, the process that has them all in memory has begun anew.
const MARK: &str = "umbercast";

/// What a page that is only a picture must not do: open a menu or anything else beside itself, as that would be on the user's
/// display. The rest it can do.
const ALONE: &str = "for (const what of ['contextmenu', 'dragstart']) addEventListener(what, e => e.preventDefault(), true);
    for (const what of ['mousedown', 'click', 'keydown']) addEventListener(what, e => {
        const at = e.composedPath()[0];
        if (e.key !== 'Tab' && at.closest?.('select:not([multiple]):not([size]), input[type=color], input[type^=date], input[type=time], input[type=month], input[type=week]')) e.preventDefault();
    }, true);";

/// A picture, as macOS gives it.
pub(crate) type Shown = Free<CFRetained<CMSampleBuffer>>;

type Heard = Arc<dyn Fn(Option<Tell>) + Send + Sync>;

/// All pages of one `Pages`, by the number that they have for the thread that has the windows.
pub(crate) struct Helper(u64);

impl Drop for Helper {
    fn drop(&mut self) {
        let number = self.0;
        on_main(move |_| drop(SIDES.with_borrow_mut(|all| all.remove(&number))));
    }
}

impl Helper {
    pub fn start(begin: Begin, heard: impl Fn(Option<Tell>) + Send + Sync + 'static) -> Result<Self> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        on_main(move |here| {
            let side = Side::new(here, number, begin.cookies, Arc::new(heard));
            SIDES.with_borrow_mut(|all| _ = all.insert(number, side));
        });
        Ok(Self(number))
    }

    pub fn tell(&mut self, what: Ask) {
        let number = self.0;
        on_main(move |here| {
            if let Some(side) = side(number) {
                side.obey(here, what);
            }
        });
    }

    #[cfg(test)]
    pub fn crash(&mut self) {
        unreachable!("it is no process of its own");
    }

    /// What has the cookies in memory ends.
    #[cfg(test)]
    pub fn forget(&mut self) {
        assert!(std::process::Command::new("pkill").args(["-KILL", "-f", "com.apple.WebKit.Networking"]).status().unwrap().success());
    }
}

/// The pictures of a page. They are on the graphics card already.
#[derive(Default)]
pub(crate) struct Room;

impl Room {
    pub fn take(&mut self, _: &Helper, shown: Shown, gpu: &Gpu, _: Size) -> Option<Picture> {
        tidy(|| capture::picture(gpu, &shown.0, false))
    }
}

thread_local!(static SIDES: RefCell<HashMap<u64, Rc<Side>>> = RefCell::default());

fn side(number: u64) -> Option<Rc<Side>> {
    SIDES.with_borrow(|all| all.get(&number).cloned())
}

fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || tidy(|| work(MainThreadMarker::new().expect("this queue is that of the main thread"))));
}

/// What the thread that has the windows knows of a `Helper`.
struct Side {
    heard: Heard,
    /// Only in memory: macOS would write what is in it as it is, also who the user is logged in as.
    ///
    /// shortcut: so what else a page keeps, such as its own settings, is gone once Umbercast ends. Take it along from macOS 26
    /// on, which can give it out and take it back, once somebody misses it.
    store: Retained<WKWebsiteDataStore>,
    cookies: RefCell<Vec<Cookie>>,
    views: RefCell<HashMap<u64, Rc<View>>>,
    timer: OnceCell<Retained<NSTimer>>,
}

impl Drop for Side {
    fn drop(&mut self) {
        self.timer.get().into_iter().for_each(|timer| timer.invalidate());
    }
}

impl Side {
    fn new(here: MainThreadMarker, number: u64, cookies: Vec<Cookie>, heard: Heard) -> Rc<Self> {
        let no: Retained<AnyObject> = NSNumber::new_bool(false).into();
        // What is written into a page stays as it was written, also its quotation marks.
        let as_written = ["WebAutomaticQuoteSubstitutionEnabled", "WebAutomaticDashSubstitutionEnabled", "WebAutomaticTextReplacementEnabled", "WebAutomaticSpellingCorrectionEnabled"].map(NSString::from_str);
        unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&NSDictionary::from_slices(&as_written.each_ref().map(|key| &**key), &[&*no; 4])) };
        let side = Rc::new(Self { heard, store: unsafe { WKWebsiteDataStore::nonPersistentDataStore(here) }, cookies: RefCell::new(cookies), views: RefCell::default(), timer: OnceCell::new() });
        side.remember();
        let look = RcBlock::new(move |_| side_looks(number));
        _ = side.timer.set(unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(LOOK, true, &look) });
        side
    }

    fn obey(&self, here: MainThreadMarker, ask: Ask) {
        let of = |number: u64| self.views.borrow().get(&number).cloned();
        match ask {
            Ask::Open(number, site) => {
                let told = Arc::new(Told { number, heard: self.heard.clone(), early: Mutex::default() });
                match View::open(here, &self.store, told.clone(), &site) {
                    Some(view) => _ = self.views.borrow_mut().insert(number, Rc::new(view)),
                    None => told.say(Tell::Failed(number, "The page could not be opened.".into())),
                }
            }
            Ask::Close(number) => drop(self.views.borrow_mut().remove(&number)),
            Ask::Seen(number, seen) => of(number).into_iter().for_each(|view| view.is_seen(seen)),
            Ask::Place(number, place) => of(number).into_iter().for_each(|view| view.dock().into_iter().for_each(|dock| dock.put(|to| to.place = place.clone()))),
            Ask::Reload(number, all) => of(number).into_iter().for_each(|view| _ = unsafe { if all { view.web.reloadFromOrigin() } else { view.web.reload() } }),
            Ask::Touch(number, touch) => of(number).into_iter().for_each(|view| view.touch(&touch)),
            // macOS makes no more pictures than there is room for.
            Ask::Taken(_) => {}
            #[cfg(test)]
            Ask::Crash(number) => of(number).into_iter().for_each(|view| {
                let process: i32 = unsafe { msg_send![&view.web, _webProcessIdentifier] };
                assert!(process > 1 && unsafe { libc::kill(process, libc::SIGKILL) } == 0);
            }),
        }
    }

    /// Gives the engine the cookies it had.
    fn remember(&self) {
        let mark = Cookie { name: MARK.into(), value: "1".into(), domain: "umbercast.invalid".into(), path: "/".into(), expires: 0, secure: false, http_only: true, same_site: 2 };
        let jar = unsafe { self.store.httpCookieStore() };
        // The mark comes last: with it, all are there.
        for cookie in self.cookies.borrow().iter().chain([&mark]).filter_map(made) {
            unsafe { jar.setCookie_completionHandler(&cookie, None) };
        }
    }

    /// What the engine has now.
    fn knows(&self, all: Vec<Retained<NSHTTPCookie>>) {
        if !all.iter().any(|cookie| cookie.name().to_string() == MARK) {
            return self.remember();
        }
        let mut now: Vec<Cookie> = all.iter().filter_map(|cookie| read(cookie)).collect();
        now.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));
        if *self.cookies.borrow() != now {
            self.cookies.replace(now.clone());
            (self.heard)(Some(Tell::Cookies(now)));
        }
    }
}

/// macOS says when a cookie changes, but not of those that the scripts of pages set. So they are looked at now and then.
fn side_looks(number: u64) {
    let Some(this) = side(number) else { return };
    let got = RcBlock::new(move |all: std::ptr::NonNull<NSArray<NSHTTPCookie>>| side(number).into_iter().for_each(|side| side.knows(unsafe { all.as_ref() }.to_vec())));
    unsafe { this.store.httpCookieStore().getAllCookies(&got) };
    // Not borrowed while the views do something.
    let views: Vec<_> = this.views.borrow().values().cloned().collect();
    views.iter().for_each(View::is_there);
}

fn made(cookie: &Cookie) -> Option<Retained<NSHTTPCookie>> {
    let text = |text: &str| Retained::<AnyObject>::from(NSString::from_str(text));
    let mut about = unsafe { vec![(NSHTTPCookieName, text(&cookie.name)), (NSHTTPCookieValue, text(&cookie.value)), (NSHTTPCookieDomain, text(&cookie.domain)), (NSHTTPCookiePath, text(&cookie.path))] };
    unsafe {
        if cookie.expires > 0 {
            about.push((NSHTTPCookieExpires, NSDate::dateWithTimeIntervalSince1970(cookie.expires as f64).into()));
        }
        if cookie.secure {
            about.push((NSHTTPCookieSecure, text("TRUE")));
        }
        if cookie.http_only {
            about.push((ns_string!("HttpOnly"), text("TRUE")));
        }
        let site = [None, Some(NSHTTPCookieSameSiteLax), Some(NSHTTPCookieSameSiteStrict)].get(cookie.same_site as usize).copied().flatten();
        about.extend(site.map(|site| (NSHTTPCookieSameSitePolicy, text(&site.to_string()))));
        let (keys, values): (Vec<&NSString>, Vec<Retained<AnyObject>>) = about.into_iter().unzip();
        NSHTTPCookie::cookieWithProperties(&NSDictionary::from_retained_objects(&keys, &values))
    }
}

/// Nothing for one that is for this time only.
fn read(cookie: &NSHTTPCookie) -> Option<Cookie> {
    let site = cookie.sameSitePolicy().map(|site| site.to_string().to_lowercase());
    Some(Cookie {
        name: cookie.name().to_string(),
        value: cookie.value().to_string(),
        domain: cookie.domain().to_string(),
        path: cookie.path().to_string(),
        expires: cookie.expiresDate().filter(|_| !cookie.isSessionOnly())?.timeIntervalSince1970() as i64,
        secure: cookie.isSecure(),
        http_only: cookie.isHTTPOnly(),
        same_site: match site.as_deref() {
            Some("lax") => 1,
            Some("strict") => 2,
            _ => 0,
        },
    })
}

/// Tells what becomes of a page.
struct Told {
    number: u64,
    heard: Heard,
    early: Mutex<Early>,
}

/// What came before the page itself was there: an empty picture, which it may well keep.
#[derive(Default)]
struct Early {
    there: bool,
    picture: Option<Shown>,
}

impl Told {
    fn say(&self, what: Tell) {
        (self.heard)(Some(what));
    }

    /// It is this page now.
    fn is_there(&self) {
        let mut early = self.early.lock().unwrap();
        early.there = true;
        self.say(Tell::Loaded(self.number));
        early.picture.take().into_iter().for_each(|picture| self.say(Tell::Picture(self.number, picture)));
    }

    fn shows(&self, picture: Shown) {
        let mut early = self.early.lock().unwrap();
        if early.there { self.say(Tell::Picture(self.number, picture)) } else { early.picture = Some(picture) }
    }
}

define_class!(
    // It has no `Drop`, and is for the main thread like all windows.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    struct Hidden;

    impl Hidden {
        /// Otherwise the page would rest: nobody sees this window, and still somebody sees its pictures.
        #[unsafe(method(occlusionState))]
        fn occlusion(&self) -> NSWindowOcclusionState {
            NSWindowOcclusionState::Visible
        }

        /// It may be larger than the display.
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain(&self, frame: NSRect, _: Option<&NSScreen>) -> NSRect {
            frame
        }
    }
);

/// Where a page in the main window is.
#[derive(Default)]
struct Put {
    place: Place,
    there: bool,
    /// What is over it, in the points of this view.
    holes: Vec<CGRect>,
}

define_class!(
    /// The part of the main window that a page has.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Put>]
    struct Dock;

    impl Dock {
        /// Counts from its upper edge, as we do.
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        /// A click on what is over the page is not for the page.
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, at: NSPoint) -> Option<Retained<NSView>> {
            let here = self.convertPoint_fromView(at, unsafe { self.superview() }.as_deref());
            let over = self.ivars().borrow().holes.iter().any(|hole| (hole.origin.x..hole.origin.x + hole.size.width).contains(&here.x) && (hole.origin.y..hole.origin.y + hole.size.height).contains(&here.y));
            if over { None } else { unsafe { msg_send![super(self), hitTest: at] } }
        }

        /// The menu of Umbercast has nothing to copy and paste with, which is where macOS would find these keys.
        #[unsafe(method(performKeyEquivalent:))]
        fn key(&self, event: &NSEvent) -> bool {
            let first = self.window().and_then(|window| window.firstResponder()).and_then(|first| first.downcast::<NSView>().ok());
            if !first.is_some_and(|first| first.isDescendantOf(self)) {
                return false.into();
            }
            // The page itself comes first.
            if unsafe { msg_send![super(self), performKeyEquivalent: event] } {
                return true.into();
            }
            let held = event.modifierFlags() & (NSEventModifierFlags::Command | NSEventModifierFlags::Shift | NSEventModifierFlags::Option | NSEventModifierFlags::Control);
            let key = event.charactersIgnoringModifiers().map(|key| key.to_string().to_lowercase()).unwrap_or_default();
            match edits(&key, held.contains(NSEventModifierFlags::Shift)).filter(|_| held.difference(NSEventModifierFlags::Shift) == NSEventModifierFlags::Command) {
                Some(what) => unsafe { NSApplication::sharedApplication(self.mtm()).sendAction_to_from(what, None, None) },
                None => false,
            }
        }
    }
);

/// What a key does together with Cmd.
fn edits(key: &str, shift: bool) -> Option<Sel> {
    Some(match (key, shift) {
        ("a", false) => sel!(selectAll:),
        ("c", false) => sel!(copy:),
        ("v", false) => sel!(paste:),
        ("x", false) => sel!(cut:),
        ("z", false) => sel!(undo:),
        ("z", true) | ("y", false) => sel!(redo:),
        _ => return None,
    })
}

impl Dock {
    fn new(here: MainThreadMarker, main: &NSView) -> Retained<Self> {
        let this = Self::alloc(here).set_ivars(RefCell::default());
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setHidden(true);
        this.setWantsLayer(true);
        main.addSubview(&this);
        // Umbercast draws all else in a layer that macOS did not make, and so does not order.
        this.layer().into_iter().for_each(|layer| layer.setZPosition(1.0));
        this
    }

    /// Puts it where it belongs. It is seen only while there is something in it.
    fn put(&self, change: impl FnOnce(&mut Put)) {
        change(&mut self.ivars().borrow_mut());
        let (Some(main), Some(window)) = (unsafe { self.superview() }, self.window()) else { return };
        let (Place { at, over }, there) = { let put = self.ivars().borrow(); (put.place.clone(), put.there) };
        let part = |[x, y, wide, high]: [i32; 4]| {
            let [x, y, wide, high] = [x, y, wide, high].map(|pixels| f64::from(pixels) / window.backingScaleFactor());
            CGRect::new(CGPoint::new(x, y), CGSize::new(wide.max(0.0), high.max(0.0)))
        };
        let mut frame = part(at);
        let holes: Vec<CGRect> = over.iter().map(|[x, y, wide, high]| part([x - at[0], y - at[1], *wide, *high])).collect();
        if !main.isFlipped() {
            frame.origin.y = main.bounds().size.height - frame.origin.y - frame.size.height;
        }
        self.setFrame(frame);
        self.subviews().iter().for_each(|web| web.setFrame(self.bounds()));
        let mask = (!holes.is_empty()).then(|| {
            let path = |of: CGRect| unsafe { CGPath::with_rect(of, std::ptr::null()) };
            let left = holes.iter().fold(path(self.bounds()), |left, hole| CGPath::new_copy_by_subtracting_path(Some(&left), Some(&path(*hole)), false).unwrap_or(left));
            let mask = CAShapeLayer::new();
            mask.setPath(Some(&left));
            mask
        });
        self.layer().into_iter().for_each(|layer| unsafe { layer.setMask(mask.as_deref().map(|mask| mask.as_ref())) });
        self.ivars().borrow_mut().holes = holes;
        self.setHidden(!(there && at[2] > 0 && at[3] > 0));
    }
}

struct Guided {
    told: Arc<Told>,
    is_file: bool,
    /// Nothing for a page that is only a picture.
    dock: Option<Retained<Dock>>,
    /// How many questions the user has not answered yet. The page waits for them.
    questions: Cell<u32>,
}

define_class!(
    /// What the engine asks and tells. It keeps a page to showing and playing.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Guided]
    struct Guide;

    unsafe impl NSObjectProtocol for Guide {}

    unsafe impl WKNavigationDelegate for Guide {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn goes(&self, _: &WKWebView, action: &WKNavigationAction, decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let good = unsafe { !action.shouldPerformDownload() } && may_go(&address(action), self.ivars().is_file);
            decide.call((if good { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
        }

        /// What it cannot show, it would save.
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn gets(&self, _: &WKWebView, response: &WKNavigationResponse, decide: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            decide.call((if unsafe { response.canShowMIMEType() } { WKNavigationResponsePolicy::Allow } else { WKNavigationResponsePolicy::Cancel },));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn there(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.ivars().told.is_there();
            self.shows(true);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_not_begin(&self, _: &WKWebView, _: Option<&WKNavigation>, e: &NSError) {
            self.fails(e);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_not_end(&self, _: &WKWebView, _: Option<&WKNavigation>, e: &NSError) {
            self.fails(e);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn crashed(&self, _: &WKWebView) {
            self.crashes();
        }
    }

    unsafe impl WKUIDelegate for Guide {
        /// A link that wants a window of its own: the user's browser opens it, if it is one in a dock. The engine only asks for
        /// what the user has clicked on.
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn window(&self, _: &WKWebView, _: &WKWebViewConfiguration, action: &WKNavigationAction, _: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            if self.ivars().dock.is_some() {
                self.ivars().told.say(Tell::Link(address(action)));
            }
            None
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn films(&self, _: &WKWebView, _: &WKSecurityOrigin, _: &WKFrameInfo, _: WKMediaCaptureType, decide: &DynBlock<dyn Fn(WKPermissionDecision)>) {
            decide.call((WKPermissionDecision::Deny,));
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn says(&self, _: &WKWebView, text: &NSString, _: &WKFrameInfo, done: &DynBlock<dyn Fn()>) {
            let done = done.copy();
            self.ask(text, None, false, move |_| done.call(()));
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn asks(&self, _: &WKWebView, text: &NSString, _: &WKFrameInfo, done: &DynBlock<dyn Fn(Bool)>) {
            let done = done.copy();
            self.ask(text, None, true, move |answer| done.call((Bool::new(answer.is_some()),)));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn asks_for(&self, _: &WKWebView, text: &NSString, first: Option<&NSString>, _: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSString)>) {
            let done = done.copy();
            self.ask(text, Some(first.unwrap_or(ns_string!(""))), true, move |answer| done.call((answer.as_deref().map_or(std::ptr::null_mut(), |text| std::ptr::from_ref(text).cast_mut()),)));
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn wants_file(&self, _: &WKWebView, wanted: &WKOpenPanelParameters, _: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            let Some(window) = self.window_of_dock() else { return done.call((std::ptr::null_mut(),)) };
            let (panel, done) = (NSOpenPanel::openPanel(self.mtm()), done.copy());
            panel.setAllowsMultipleSelection(unsafe { wanted.allowsMultipleSelection() });
            let chosen = panel.clone();
            panel.beginSheetModalForWindow_completionHandler(&window, &RcBlock::new(move |answer: NSModalResponse| {
                let files = (answer == NSModalResponseOK).then(|| chosen.URLs());
                done.call((files.as_deref().map_or(std::ptr::null_mut(), |files| std::ptr::from_ref(files).cast_mut()),));
            }));
        }
    }
);

fn address(action: &WKNavigationAction) -> String {
    unsafe { action.request() }.URL().and_then(|url| url.absoluteString()).map(|address| address.to_string()).unwrap_or_default()
}

impl Guide {
    fn new(here: MainThreadMarker, guided: Guided) -> Retained<Self> {
        let this = Self::alloc(here).set_ivars(guided);
        unsafe { msg_send![super(this), init] }
    }

    fn shows(&self, there: bool) {
        self.ivars().dock.iter().for_each(|dock| dock.put(|to| to.there = there));
    }

    fn crashes(&self) {
        self.shows(false);
        self.ivars().told.say(Tell::Crashed(self.ivars().told.number));
    }

    fn fails(&self, e: &NSError) {
        let web = &*e.domain() == unsafe { NSURLErrorDomain };
        let why = match e.code() {
            // It gave way to another, or may not go there: those are 102 and 204 of WebKit itself.
            NSURLErrorCancelled if web => return,
            102 | 204 if !web => return,
            -1206..=-1200 if web => "The page cannot prove whose it is, so it was not opened.",
            _ => "The page cannot be reached.",
        };
        self.shows(false);
        self.ivars().told.say(Tell::Failed(self.ivars().told.number, why.into()));
    }

    fn window_of_dock(&self) -> Option<Retained<NSWindow>> {
        self.ivars().dock.as_ref()?.window()
    }

    /// Asks the user what a page in a dock wants to know, which may be a text. A page that is only a picture is told no: nobody
    /// could answer it.
    fn ask(&self, text: &NSString, first: Option<&NSString>, may_refuse: bool, done: impl Fn(Option<Retained<NSString>>) + 'static) {
        let Some(window) = self.window_of_dock() else { return done(None) };
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(ns_string!("The page says:"));
        alert.setInformativeText(text);
        alert.addButtonWithTitle(ns_string!("OK"));
        if may_refuse {
            alert.addButtonWithTitle(ns_string!("Cancel"));
        }
        let field = first.map(|first| {
            let field = NSTextField::textFieldWithString(first, self.mtm());
            field.setFrame(NSRect::new(NSPoint::ZERO, CGSize::new(260.0, 24.0)));
            alert.setAccessoryView(Some(&field));
            field
        });
        self.ivars().questions.set(self.ivars().questions.get() + 1);
        let this = self.retain();
        let answered = RcBlock::new(move |answer: NSModalResponse| {
            this.ivars().questions.set(this.ivars().questions.get() - 1);
            let text = || field.as_ref().map_or_else(NSString::new, |field| field.stringValue());
            done((answer == NSAlertFirstButtonReturn).then(text));
        });
        alert.beginSheetModalForWindow_completionHandler(&window, Some(&answered));
    }
}

enum Frame {
    /// And how many pixels of the page a point has.
    Window(Retained<Hidden>, f64),
    Dock(Retained<Dock>),
}

/// A page that is open.
struct View {
    web: Retained<WKWebView>,
    /// The engine itself does not keep it.
    guide: Retained<Guide>,
    frame: Frame,
    size: Size,
    fps: u32,
    /// Ends the pictures once it is dropped.
    film: OnceCell<Sender<()>>,
    /// Which button is held.
    held: Cell<Option<u8>>,
    /// How often it was looked whether the page has answered, since it was asked.
    asked: Cell<u32>,
}

impl Drop for View {
    fn drop(&mut self) {
        match &self.frame {
            Frame::Window(window, _) => window.close(),
            Frame::Dock(dock) => dock.removeFromSuperview(),
        }
    }
}

impl View {
    fn open(here: MainThreadMarker, store: &WKWebsiteDataStore, told: Arc<Told>, site: &Opening) -> Option<Self> {
        let address = NSURL::URLWithString(&NSString::from_str(&site.address))?;
        let (frame, dock) = match site.window {
            // It is the view of our main window, which is there for as long as Umbercast runs.
            Some(main) => { let dock = Dock::new(here, unsafe { (main as *const NSView).as_ref() }?); (Frame::Dock(dock.clone()), Some(dock)) }
            None => (hidden(here, site.size), None),
        };
        let web = unsafe {
            let how = WKWebViewConfiguration::new(here);
            how.setWebsiteDataStore(store);
            // The sound of an alert waits for no click.
            how.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::None);
            // Some pages want to know a browser. This is the one that has the same engine: its version was that of macOS and 3
            // until both were counted by the year.
            let system = NSProcessInfo::processInfo().operatingSystemVersion().majorVersion;
            how.setApplicationNameForUserAgent(Some(&NSString::from_str(&format!("Version/{}.0 Safari/605.1.15", if system < 26 { system + 3 } else { system }))));
            // An alert that nobody sees now is still to be heard.
            how.preferences().setInactiveSchedulingPolicy(WKInactiveSchedulingPolicy::None);
            how.preferences().setJavaScriptCanOpenWindowsAutomatically(false);
            let script = |text: &str, main_only: bool| how.userContentController().addUserScript(&WKUserScript::initWithSource_injectionTime_forMainFrameOnly(WKUserScript::alloc(here), &NSString::from_str(text), WKUserScriptInjectionTime::AtDocumentStart, main_only));
            if dock.is_none() {
                script(ALONE, false);
            }
            if !site.css.trim().is_empty() {
                script(&dressed(&site.css), true);
            }
            WKWebView::initWithFrame_configuration(WKWebView::alloc(here), NSRect::ZERO, &how)
        };
        // What Apple only has for itself. Without them, a page is not seen through, and is heard.
        unsafe {
            if dock.is_none() && web.respondsToSelector(sel!(_setDrawsBackground:)) {
                let _: () = msg_send![&web, _setDrawsBackground: false];
            }
            if site.mute && web.respondsToSelector(sel!(_setPageMuted:)) {
                let _: () = msg_send![&web, _setPageMuted: 1isize];
            }
        }
        match &frame {
            Frame::Dock(dock) => dock.addSubview(&web),
            Frame::Window(window, scale) => {
                let all = window.contentView()?;
                web.setFrame(all.bounds());
                unsafe { web.setPageZoom(1.0 / scale) };
                all.addSubview(&web);
            }
        }
        let guide = Guide::new(here, Guided { told, is_file: site.file.is_some(), dock, questions: Cell::default() });
        unsafe {
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*guide)));
            web.setUIDelegate(Some(ProtocolObject::from_ref(&*guide)));
            match site.file.as_deref().and_then(readable) {
                Some(near) => _ = web.loadFileURL_allowingReadAccessToURL(&address, &NSURL::fileURLWithPath(&NSString::from_str(&near.to_string_lossy()))),
                None => _ = web.loadRequest(&NSURLRequest::requestWithURL(&address)),
            }
        }
        let this = Self { web, guide, frame, size: site.size, fps: site.fps, film: OnceCell::new(), held: Cell::default(), asked: Cell::default() };
        this.is_seen(site.seen);
        Some(this)
    }

    fn dock(&self) -> Option<&Dock> {
        if let Frame::Dock(dock) = &self.frame { Some(dock) } else { None }
    }

    /// While nobody sees it, the page rests, and its last picture stays.
    fn is_seen(&self, seen: bool) {
        let Frame::Window(window, scale) = &self.frame else { return };
        if !seen {
            return window.orderOut(None);
        }
        window.orderFrontRegardless();
        self.film.get_or_init(|| {
            let (end, open) = channel();
            let (told, number, points) = (self.guide.ivars().told.clone(), window.windowNumber() as u32, window.frame().size);
            // That of the page, or a pixel more if it has half a point.
            let (size, fps) = (((points.width * scale) as u32, (points.height * scale) as u32), self.fps);
            debug_assert!(size.0 >= self.size.0 && size.1 >= self.size.1);
            // It waits for macOS, which the main thread must not.
            thread::spawn(move || film(&told, number, size, fps, &open).unwrap_or_else(|e| told.say(Tell::Failed(told.number, say(&e)))));
            end
        });
    }

    /// Asks the page for a sign of life.
    fn is_there(self: &Rc<Self>) {
        match self.asked.get() {
            _ if self.guide.ivars().questions.get() > 0 => {}
            0 => {
                self.asked.set(1);
                let this = Rc::downgrade(self);
                let answered = RcBlock::new(move |_: *mut AnyObject, _: *mut NSError| this.upgrade().into_iter().for_each(|this| this.asked.set(0)));
                unsafe { self.web.evaluateJavaScript_completionHandler(ns_string!("1"), Some(&answered)) };
            }
            SILENT => {
                // It would go on, and keep the computer busy.
                if self.web.respondsToSelector(sel!(_killWebContentProcess)) {
                    let _: () = unsafe { msg_send![&self.web, _killWebContentProcess] };
                }
                self.guide.crashes();
            }
            times => self.asked.set(times + 1),
        }
    }

    /// Hands it an event as if it came from the user, who has it only as a picture.
    fn touch(&self, touch: &Touch) {
        let Frame::Window(window, scale) = &self.frame else { return };
        let (web, high, now) = (&self.web, window.frame().size.height, NSProcessInfo::processInfo().systemUptime());
        let at = |x: f32, y: f32| NSPoint::new(f64::from(x) / scale, high - f64::from(y) / scale);
        let mouse = |kind: [NSEventType; 3], button: u8, x: f32, y: f32, times: u32| {
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(kind[usize::from(button.min(2))], at(x, y), NSEventModifierFlags::empty(), now, window.windowNumber(), None, 0, times as isize, 1.0)
        };
        if !matches!(touch, Touch::Move(..) | Touch::Wheel(..)) {
            window.makeFirstResponder(Some(web));
        }
        match touch {
            Touch::Move(x, y) => {
                let Some(event) = mouse(self.held.get().map_or([NSEventType::MouseMoved; 3], |_| [NSEventType::LeftMouseDragged, NSEventType::OtherMouseDragged, NSEventType::RightMouseDragged]), self.held.get().unwrap_or(0), *x, *y, 0) else { return };
                match self.held.get() {
                    None => web.mouseMoved(&event),
                    Some(0) => web.mouseDragged(&event),
                    Some(1) => web.otherMouseDragged(&event),
                    Some(_) => web.rightMouseDragged(&event),
                }
            }
            Touch::Press(x, y, button, times) => {
                let Some(event) = mouse([NSEventType::LeftMouseDown, NSEventType::OtherMouseDown, NSEventType::RightMouseDown], *button, *x, *y, *times) else { return };
                self.held.set(Some(*button));
                match button {
                    0 => web.mouseDown(&event),
                    1 => web.otherMouseDown(&event),
                    _ => web.rightMouseDown(&event),
                }
            }
            Touch::Release(x, y, button, times) => {
                let Some(event) = mouse([NSEventType::LeftMouseUp, NSEventType::OtherMouseUp, NSEventType::RightMouseUp], *button, *x, *y, *times) else { return };
                self.held.set(None);
                match button {
                    0 => web.mouseUp(&event),
                    1 => web.otherMouseUp(&event),
                    _ => web.rightMouseUp(&event),
                }
            }
            Touch::Wheel(x, y, right, down) => {
                let far = |pixels: f32| -(f64::from(pixels) / scale).round() as i32;
                let Some(event) = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, far(*down), far(*right), 0) else { return };
                // It is of no window, so its place counts from the corner of the display, where this window is too. Only that
                // one of the two counts from above.
                let (at, display) = (at(*x, *y), NSScreen::screens(window.mtm()).firstObject().map_or(0.0, |main| main.frame().size.height));
                CGEvent::set_location(Some(&event), CGPoint::new(at.x, display - at.y));
                NSEvent::eventWithCGEvent(&event).into_iter().for_each(|event| web.scrollWheel(&event));
            }
            Touch::Write(text) => {
                let nowhere = NSRange::new(isize::MAX as usize, 0);
                let _: () = unsafe { msg_send![web, insertText: &*NSString::from_str(text), replacementRange: nowhere] };
            }
            Touch::Key { key, down, shift, ctrl, alt, .. } => {
                let Some((code, sign)) = key_of(*key) else { return };
                let (kind, sign) = (if *down { NSEventType::KeyDown } else { NSEventType::KeyUp }, NSString::from_str(sign));
                let held = [(*shift, NSEventModifierFlags::Shift), (*ctrl, NSEventModifierFlags::Command), (*alt, NSEventModifierFlags::Option)];
                let held = held.into_iter().filter(|(is, _)| *is).map(|(_, key)| key).collect();
                let Some(event) = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(kind, NSPoint::ZERO, held, now, window.windowNumber(), None, &sign, &sign, false, code) else { return };
                if *down { web.keyDown(&event) } else { web.keyUp(&event) }
                // Safari has these in its menu.
                edits(&sign.to_string(), *shift).filter(|_| *ctrl && *down).into_iter().for_each(|what| _ = unsafe { web.tryToPerform_with(what, None) });
            }
        }
    }
}

/// The number that a Mac has for a key, and the sign it makes, from the number that Windows gives it.
fn key_of(key: u16) -> Option<(u16, &'static str)> {
    Some(match key {
        0x08 => (51, "\u{7f}"),
        0x09 => (48, "\t"),
        0x0D => (36, "\r"),
        0x21 => (116, "\u{f72c}"),
        0x22 => (121, "\u{f72d}"),
        0x23 => (119, "\u{f72b}"),
        0x24 => (115, "\u{f729}"),
        0x25 => (123, "\u{f702}"),
        0x26 => (126, "\u{f700}"),
        0x27 => (124, "\u{f703}"),
        0x28 => (125, "\u{f701}"),
        0x2E => (117, "\u{f728}"),
        0x41 => (0, "a"),
        0x59 => (16, "y"),
        0x5A => (6, "z"),
        _ => return None,
    })
}

/// A window for a page that is only a picture. A pixel of the page is one of the display that it is on.
///
/// shortcut: how many pixels a point has is only looked up here. When the user changes it later, macOS makes the pictures
/// larger or smaller, so they are as large as before, but less sharp. Open the page anew once somebody sees it.
fn hidden(here: MainThreadMarker, size: Size) -> Frame {
    let frame = |scale: f64| NSRect::new(NSPoint::ZERO, CGSize::new((f64::from(size.0) / scale).ceil(), (f64::from(size.1) / scale).ceil()));
    let window = Hidden::alloc(here).set_ivars(());
    let window: Retained<Hidden> = unsafe { msg_send![super(window), initWithContentRect: frame(1.0), styleMask: NSWindowStyleMask::Borderless, backing: NSBackingStoreType::Buffered, defer: false] };
    let scale = window.backingScaleFactor().max(1.0);
    window.setFrame_display(frame(scale), false);
    unsafe { window.setReleasedWhenClosed(false) };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    window.setExcludedFromWindowsMenu(true);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    window.setColorSpace(Some(&NSColorSpace::sRGBColorSpace()));
    // Also while something fills the display, such as a game.
    window.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle | NSWindowCollectionBehavior::FullScreenAuxiliary);
    window.setLevel(CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) as isize - 1);
    Frame::Window(window, scale)
}

/// Gives the pictures of a window of ours, until nobody has the other end of `open`. macOS may end them, as when the displays
/// change: then they begin again.
fn film(told: &Arc<Told>, window: u32, size: Size, fps: u32, open: &Receiver<()>) -> Result<()> {
    loop {
        let stream = tidy(|| {
            let own = kit::own()?;
            let window = unsafe { own.windows() }.iter().find(|w| unsafe { w.windowID() } == window).ok_or_else(|| wrong("macOS gives no pictures of web pages"))?;
            let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
            let to = told.clone();
            Stream::start(&filter, &capture::settings(size, fps.max(1) as i32, false), SCStreamOutputType::Screen, move |_, buffer| {
                if capture::shape(buffer).is_some() {
                    to.shows(Free(Type::retain(buffer)));
                }
            })
        })?;
        loop {
            match open.recv_timeout(REST) {
                Err(RecvTimeoutError::Timeout) if stream.ended() => break,
                Err(RecvTimeoutError::Timeout) => {}
                _ => return Ok(()),
            }
        }
    }
}

/// The main thread, for as long as this is there. That of a program that runs tests waits for them, so it can do meanwhile what
/// that of Umbercast does.
#[cfg(test)]
pub(crate) struct Main;

#[cfg(test)]
mod main {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use objc2_app_kit::{NSApplicationActivationPolicy, NSEventMask};
    use objc2_foundation::NSDefaultRunLoopMode;

    use super::*;

    static LENT: AtomicUsize = AtomicUsize::new(0);
    static RUNS: AtomicBool = AtomicBool::new(false);

    extern "C" fn run(_: libc::c_int) {
        let Some(here) = MainThreadMarker::new().filter(|_| !RUNS.swap(true, Ordering::SeqCst)) else { return };
        let app = NSApplication::sharedApplication(here);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        loop {
            while LENT.load(Ordering::SeqCst) > 0 {
                tidy(|| {
                    let event = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&NSDate::dateWithTimeIntervalSinceNow(0.05)), unsafe { NSDefaultRunLoopMode }, true);
                    event.into_iter().for_each(|event| app.sendEvent(&event));
                });
            }
            RUNS.store(false, Ordering::SeqCst);
            // Somebody may have wanted it again just before.
            if LENT.load(Ordering::SeqCst) == 0 || RUNS.swap(true, Ordering::SeqCst) {
                return;
            }
        }
    }

    impl Main {
        pub fn lend() -> Self {
            LENT.fetch_add(1, Ordering::SeqCst);
            // The only way into a thread that waits. macOS sends it to the first thread there is, which is that one.
            unsafe { libc::signal(libc::SIGUSR2, run as extern "C" fn(libc::c_int) as libc::sighandler_t) };
            while !RUNS.load(Ordering::SeqCst) {
                // It may still be writing the name of the test.
                thread::sleep(Duration::from_millis(20));
                unsafe { libc::kill(libc::getpid(), libc::SIGUSR2) };
            }
            Self
        }
    }

    impl Drop for Main {
        fn drop(&mut self) {
            LENT.fetch_sub(1, Ordering::SeqCst);
        }
    }
}
