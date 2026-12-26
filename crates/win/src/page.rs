//! Web pages, with WebView2: the engine of Edge, which is a part of Windows 11. For a source, a page is laid
//! out where nobody sees it, and Windows captures that. In a dock it is a window inside the main one.
//!
//! A page shows and plays. It gets no camera, microphone or place, saves no file, opens no window and no
//! program, and one that is a file of the user's cannot reach another computer's files.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusty_core::project::Size;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::UI::Composition::{Compositor, ContainerVisual};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThreadId, SetWaitableTimer, TIMER_ALL_ACCESS};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions};
use windows::Win32::UI::Shell::{ShellExecuteW, UrlCreateFromPathW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, HSTRING, Interface, PCWSTR, PWSTR, Result, w};
use windows_numerics::Vector2;

use crate::gpu::{Gpu, Picture, Pool};
use crate::say;

/// How long until a page that did not load is tried again, and one that crashed: what crashes each time must
/// not keep the computer busy.
const AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const SOON: Duration = Duration::from_secs(1);

#[derive(Clone, PartialEq)]
pub enum At {
    /// An address. It is never written anywhere from here: that of an alert is as good as a password.
    Web(String),
    File(PathBuf),
}

/// A page, and how it is shown.
#[derive(Clone, PartialEq)]
pub struct Site {
    pub at: At,
    pub size: Size,
    pub fps: u32,
    /// Style of the user's, over the page's own.
    pub css: String,
    pub mute: bool,
    /// Closed while it is in no scene that is shown.
    pub close: bool,
    /// Loaded again each time viewers get to see it.
    pub refresh: bool,
}

/// Who needs a page.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Seen {
    /// A scene that is shown has it.
    pub shown: bool,
    /// Viewers see that scene.
    pub on_air: bool,
    /// And there is anybody to look.
    pub looked: bool,
}

/// Where in the main window a page is, in pixels.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Place {
    /// Left, top, width and height.
    pub at: [i32; 4],
    /// What is over it, such as a menu. The page is a window of its own, so it has holes there.
    pub over: Vec<[i32; 4]>,
}

/// What a user does to a page that is only a picture.
#[derive(Clone, PartialEq, Debug)]
pub enum Touch {
    Move(f32, f32),
    /// Where, which button (0 left, 1 middle, 2 right), and how often in a row.
    Press(f32, f32, u8, u32),
    Release(f32, f32, u8, u32),
    /// Where, and how far to the right and down, in pixels.
    Wheel(f32, f32, f32, f32),
    Write(String),
    /// What pages call the key, the number that Windows gives it, and whether Shift, Ctrl and Alt are held with it.
    Key { name: &'static str, key: u16, down: bool, shift: bool, ctrl: bool, alt: bool },
}

#[derive(Default)]
struct Face {
    picture: Option<Picture>,
    trouble: Option<String>,
}

enum To {
    Pictures(Gpu),
    /// Inside this one.
    Window(isize),
}

enum Order {
    Open(u64, Box<Site>, To, Arc<Mutex<Face>>),
    Seen(u64, Seen),
    Place(u64, Place),
    Refresh(u64),
    Touch(u64, Touch),
    Close(u64),
    /// Something of the engine's own, for tests.
    #[cfg(test)]
    Call(u64, &'static str),
}

/// The engine, which begins with the first page and ends with the last.
#[derive(Clone)]
pub struct Pages(Arc<Desk>);

struct Desk {
    orders: Mutex<(Sender<Order>, u64)>,
    thread: u32,
}

impl Pages {
    /// What pages keep, as cookies, goes into `folder`.
    pub fn start(folder: PathBuf) -> Self {
        let ((orders, mine), (tell, told)) = (channel(), channel());
        std::thread::spawn(move || {
            // Makes the queue that others post to.
            _ = unsafe { PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE) };
            _ = tell.send(unsafe { GetCurrentThreadId() });
            Engine { folder, edge: Edge::Gone(None), compositor: None, hidden: HWND::default(), pages: HashMap::new(), news: Rc::default() }.run(&mine);
        });
        Self(Arc::new(Desk { orders: Mutex::new((orders, 0)), thread: told.recv().unwrap_or(0) }))
    }

    /// Opens a page that is only a picture.
    pub fn open(&self, gpu: &Gpu, site: Site) -> Page {
        self.make(site, To::Pictures(gpu.clone()))
    }

    /// Opens one in a window. It is not seen before it has a place.
    pub fn dock(&self, window: isize, site: Site) -> Page {
        let page = self.make(site, To::Window(window));
        page.seen(Seen { shown: true, on_air: false, looked: true });
        page
    }

    fn make(&self, site: Site, to: To) -> Page {
        let id = {
            let mut orders = self.0.orders.lock().unwrap();
            orders.1 += 1;
            orders.1
        };
        let face: Arc<Mutex<Face>> = Arc::default();
        self.order(Order::Open(id, Box::new(site), to, face.clone()));
        Page { pages: self.clone(), id, face, was: Mutex::default() }
    }

    fn order(&self, order: Order) {
        _ = self.0.orders.lock().unwrap().0.send(order);
        _ = unsafe { PostThreadMessageW(self.0.thread, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // The thread looks after its messages first, so it has to hear that nobody orders anything any more.
        let (nobody, _) = channel();
        self.orders.get_mut().unwrap().0 = nobody;
        _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

/// A page, open until this is dropped.
pub struct Page {
    pages: Pages,
    id: u64,
    face: Arc<Mutex<Face>>,
    was: Mutex<(Seen, Option<Place>)>,
}

impl Page {
    pub fn picture(&self) -> Option<Picture> {
        self.face.lock().unwrap().picture.clone()
    }

    pub fn trouble(&self) -> Option<String> {
        self.face.lock().unwrap().trouble.clone()
    }

    pub fn seen(&self, seen: Seen) {
        if std::mem::replace(&mut self.was.lock().unwrap().0, seen) != seen {
            self.pages.order(Order::Seen(self.id, seen));
        }
    }

    pub fn place(&self, place: &Place) {
        let was = &mut self.was.lock().unwrap().1;
        if was.as_ref() != Some(place) {
            *was = Some(place.clone());
            self.pages.order(Order::Place(self.id, place.clone()));
        }
    }

    /// Loads it again, and nothing of it from what is kept.
    pub fn refresh(&self) {
        self.pages.order(Order::Refresh(self.id));
    }

    pub fn touch(&self, touch: Touch) {
        self.pages.order(Order::Touch(self.id, touch));
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.pages.order(Order::Close(self.id));
    }
}

/// What the engine says, later and on the same thread.
enum News {
    Edge(Result<ICoreWebView2Environment>),
    Made(u64, Result<ICoreWebView2Controller>),
    Loaded(u64),
    Failed(u64, String),
    /// The process of a page ended; or of all of them.
    Crashed(u64, bool),
}

type Told = Rc<RefCell<VecDeque<News>>>;

enum Edge {
    /// Not there; not before then, if it could not be made.
    Gone(Option<Instant>),
    Making,
    There(ICoreWebView2Environment3),
}

struct Engine {
    folder: PathBuf,
    edge: Edge,
    compositor: Option<Compositor>,
    /// WebView2 wants a window, also for what is in none.
    hidden: HWND,
    pages: HashMap<u64, Open>,
    news: Told,
}

struct Open {
    site: Site,
    to: To,
    place: Place,
    frame: Option<Frame>,
    face: Arc<Mutex<Face>>,
    seen: Seen,
    state: State,
    /// When the next picture is due.
    due: Instant,
    pool: Pool,
}

enum State {
    /// Not open; not before then.
    Shut(Option<Instant>),
    Making,
    There(View),
}

struct View {
    controller: ICoreWebView2Controller,
    web: ICoreWebView2,
    easel: Option<Easel>,
    /// Something of it can be seen.
    there: bool,
    /// It did not load, and is loaded again then.
    again: Option<Instant>,
}

impl Drop for View {
    fn drop(&mut self) {
        self.easel = None;
        _ = unsafe { self.controller.Close() };
    }
}

/// What a page is laid out on for its picture.
struct Easel {
    whole: ContainerVisual,
    page: ContainerVisual,
    frames: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    odd: bool,
}

impl Drop for Easel {
    fn drop(&mut self) {
        _ = self.session.Close();
        _ = self.frames.Close();
    }
}

/// The window that a page in the main one is in: the engine wants one of its own thread.
struct Frame(HWND);

impl Drop for Frame {
    fn drop(&mut self) {
        // It is gone already if the main one is.
        _ = unsafe { DestroyWindow(self.0) };
    }
}

impl Frame {
    fn new(window: isize) -> Result<Self> {
        Ok(Self(unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), None, WS_CHILD | WS_CLIPCHILDREN, 0, 0, 1, 1, Some(HWND(window as _)), None, None, None)? }))
    }

    fn put(&self, place: &Place, shown: bool) {
        let [x, y, wide, high] = place.at;
        unsafe {
            let whole = CreateRectRgn(0, 0, wide, high);
            for [left, top, w, h] in &place.over {
                let hole = CreateRectRgn(left - x, top - y, left - x + w, top - y + h);
                CombineRgn(Some(whole), Some(whole), Some(hole), RGN_DIFF);
                _ = DeleteObject(hole.into());
            }
            // It belongs to the window now.
            SetWindowRgn(self.0, Some(whole), true);
            _ = SetWindowPos(self.0, Some(HWND_TOP), x, y, wide, high, SWP_NOACTIVATE | if shown { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW });
        }
    }
}

impl Engine {
    fn run(mut self, orders: &Receiver<Order>) {
        let (_queue, timer) = unsafe {
            _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            // Compositions work through one.
            let options = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
            (CreateDispatcherQueueController(options), CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).ok())
        };
        loop {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe {
                    _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            // After the messages: the one that says that there is an order comes after that order.
            loop {
                match orders.try_recv() {
                    Ok(order) => self.obey(order),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            loop {
                let Some(news) = self.news.borrow_mut().pop_front() else { break };
                self.hear(news);
            }
            let next = self.step(Instant::now());
            wait(timer, next);
        }
    }

    fn obey(&mut self, order: Order) {
        match order {
            Order::Open(id, site, to, face) => {
                let page = Open { site: *site, to, place: Place::default(), frame: None, face, seen: Seen::default(), state: State::Shut(None), due: Instant::now(), pool: Pool::default() };
                self.pages.insert(id, page);
            }
            Order::Close(id) => _ = self.pages.remove(&id),
            Order::Seen(id, seen) => self.pages.get_mut(&id).into_iter().for_each(|page| page.is_seen(seen)),
            Order::Place(id, place) => {
                let Some(page) = self.pages.get_mut(&id) else { return };
                page.place = place;
                page.put();
            }
            // As Ctrl+F5 does.
            Order::Refresh(id) => self.call(id, "Page.reload", "{\"ignoreCache\":true}"),
            Order::Touch(id, touch) => touch.calls().iter().for_each(|(what, how)| self.call(id, what, how)),
            #[cfg(test)]
            Order::Call(id, what) => self.call(id, what, "{}"),
        }
    }

    fn call(&self, id: u64, what: &str, how: &str) {
        if let Some(Open { state: State::There(view), .. }) = self.pages.get(&id) {
            _ = unsafe { view.web.CallDevToolsProtocolMethod(&HSTRING::from(what), &HSTRING::from(how), None) };
        }
    }

    fn hear(&mut self, news: News) {
        let now = Instant::now();
        match news {
            News::Edge(made) => match made.and_then(|edge| edge.cast()) {
                Ok(edge) => {
                    _ = drop_dumps(&edge);
                    self.edge = Edge::There(edge);
                }
                Err(e) => self.has_no_edge(&e),
            },
            News::Made(id, made) => {
                let page = self.pages.get_mut(&id).filter(|page| matches!(page.state, State::Making));
                let (Some(page), Some(compositor)) = (page, &self.compositor) else {
                    // Nobody wants it any more.
                    return made.iter().for_each(|c| _ = unsafe { c.Close() });
                };
                page.state = match made.and_then(|controller| page.view(id, controller, compositor, &self.news)) {
                    Ok(view) => State::There(view),
                    Err(e) => {
                        page.fails(say(&e));
                        State::Shut(Some(now + AGAIN))
                    }
                };
            }
            News::Loaded(id) => {
                let Some(page) = self.pages.get_mut(&id) else { return };
                if let State::There(view) = &mut page.state {
                    (view.there, view.again) = (true, None);
                    _ = forget(&view.web);
                    page.face.lock().unwrap().trouble = None;
                    page.put();
                }
            }
            News::Failed(id, why) => {
                let Some(page) = self.pages.get_mut(&id) else { return };
                if let State::There(view) = &mut page.state {
                    (view.there, view.again) = (false, Some(now + AGAIN));
                    _ = forget(&view.web);
                    page.fails(why);
                    page.put();
                }
            }
            News::Crashed(id, all) => {
                if all {
                    self.edge = Edge::Gone(Some(now + SOON));
                }
                for (_, page) in self.pages.iter_mut().filter(|(one, _)| all || **one == id) {
                    page.fails("The page stopped working.".into());
                    page.state = State::Shut(Some(now + SOON));
                    page.put();
                }
            }
        }
    }

    fn has_no_edge(&mut self, e: &Error) {
        let why = if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() { "Microsoft Edge WebView2 is missing on this computer. It is free, and comes from Microsoft.".into() } else { say(e) };
        self.pages.values_mut().for_each(|page| page.fails(why.clone()));
        self.edge = Edge::Gone(Some(Instant::now() + AGAIN));
    }

    /// Goes on with everything. Says when there is more to do.
    fn step(&mut self, now: Instant) -> Option<Instant> {
        let mut wanted = false;
        for page in self.pages.values_mut().filter(|page| page.is_wanted()) {
            if matches!(page.state, State::Shut(until) if until.is_none_or(|until| until <= now)) {
                match address(&page.site.at) {
                    Ok(_) => page.state = State::Shut(None),
                    // Such as a file that is not there: the engine is not needed to find out.
                    Err(why) => {
                        page.fails(why);
                        page.state = State::Shut(Some(now + AGAIN));
                        continue;
                    }
                }
            }
            wanted = true;
        }
        if !wanted {
            // Its processes end.
            if self.pages.values().all(|page| matches!(page.state, State::Shut(_))) && matches!(self.edge, Edge::There(_)) {
                self.edge = Edge::Gone(None);
            }
        } else if let Edge::Gone(until) = self.edge
            && until.is_none_or(|until| until <= now)
        {
            self.edge = Edge::Making;
            if let Err(e) = self.make_edge() {
                self.has_no_edge(&e);
            }
        }
        if let Edge::There(edge) = &self.edge {
            for (id, page) in &mut self.pages {
                if page.is_wanted() && matches!(page.state, State::Shut(None)) {
                    page.state = match page.make(*id, edge, self.hidden, &self.news) {
                        Ok(()) => State::Making,
                        Err(e) => {
                            page.fails(say(&e));
                            State::Shut(Some(now + AGAIN))
                        }
                    };
                }
                page.look(now);
            }
        }
        let edge = if let Edge::Gone(until) = self.edge { until.filter(|_| wanted) } else { None };
        self.pages.values().filter_map(Open::next).chain(edge).min()
    }

    fn make_edge(&mut self) -> Result<()> {
        if self.compositor.is_none() {
            self.hidden = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None)? };
            self.compositor = Some(Compositor::new()?);
        }
        let options = CoreWebView2EnvironmentOptions::default();
        unsafe {
            // The sound of an alert waits for no click.
            options.set_additional_browser_arguments("--autoplay-policy=no-user-gesture-required".into());
            // What is in memory when it crashes stays here: Microsoft gets no copy.
            options.set_is_custom_crash_reporting_enabled(true);
        }
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let news = self.news.clone();
        let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, edge| {
            news.borrow_mut().push_back(News::Edge(result.and_then(|()| edge.ok_or_else(Error::empty))));
            wake();
            Ok(())
        }));
        unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(self.folder.as_path()), &options, &done) }
    }
}

/// Takes the addresses of pages out of what the engine keeps: whoever has that of an alert can use it. What a page
/// itself keeps stays, such as that the user is logged in.
fn forget(web: &ICoreWebView2) -> Result<()> {
    let what = COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY | COREWEBVIEW2_BROWSING_DATA_KINDS_DOWNLOAD_HISTORY | COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE;
    let done = ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
    unsafe { web.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile2>()?.ClearBrowsingData(what, &done) }
}

/// Removes what was in the memory of pages when they crashed.
fn drop_dumps(edge: &ICoreWebView2Environment3) -> Result<()> {
    let mut folder = PWSTR::null();
    unsafe { edge.cast::<ICoreWebView2Environment11>()?.FailureReportFolderPath(&mut folder)? };
    for file in std::fs::read_dir(take_pwstr(folder)).into_iter().flatten().flatten() {
        _ = std::fs::remove_file(file.path());
    }
    Ok(())
}

/// Lets the thread go around once more: some of what is told comes while it asks, and not as a message.
fn wake() {
    _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0)) };
}

/// Until then, or a message.
fn wait(timer: Option<HANDLE>, until: Option<Instant>) {
    let left = until.map(|until| until.saturating_duration_since(Instant::now()));
    unsafe {
        // What Windows offers otherwise is up to 15 ms late.
        let timer = left.zip(timer).and_then(|(left, timer)| SetWaitableTimer(timer, &-(left.as_nanos() as i64 / 100).max(1), 0, None, None, false).is_ok().then_some(timer));
        let millis = if timer.is_some() { u32::MAX } else { left.map_or(u32::MAX, |left| left.as_millis() as u32) };
        MsgWaitForMultipleObjectsEx(timer.as_ref().map(std::slice::from_ref), millis, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    }
}

impl Open {
    fn is_wanted(&self) -> bool {
        self.seen.shown || !self.site.close
    }

    fn is_seen(&mut self, seen: Seen) {
        let was = std::mem::replace(&mut self.seen, seen);
        if !self.is_wanted() {
            self.state = State::Shut(None);
            self.face.lock().unwrap().picture = None;
            return;
        }
        let State::There(view) = &self.state else { return };
        unsafe {
            _ = view.controller.SetIsVisible(seen.shown && seen.looked);
            if self.site.refresh && seen.on_air && !was.on_air {
                _ = view.web.Reload();
            }
        }
    }

    fn fails(&mut self, why: String) {
        let mut face = self.face.lock().unwrap();
        (face.picture, face.trouble) = (None, Some(why));
    }

    /// Puts its window where it belongs. It is seen only while there is something in it.
    fn put(&self) {
        let (Some(frame), place) = (&self.frame, &self.place) else { return };
        let view = if let State::There(view) = &self.state { Some(view) } else { None };
        frame.put(place, view.is_some_and(|v| v.there) && place.at[2] > 0 && place.at[3] > 0);
        if let Some(view) = view {
            let [_, _, right, bottom] = place.at;
            unsafe {
                _ = view.controller.SetBounds(RECT { left: 0, top: 0, right, bottom });
                _ = view.controller.NotifyParentWindowPositionChanged();
            }
        }
    }

    fn make(&mut self, id: u64, edge: &ICoreWebView2Environment3, hidden: HWND, news: &Told) -> Result<()> {
        let news = news.clone();
        let made = move |made: Result<ICoreWebView2Controller>| {
            news.borrow_mut().push_back(News::Made(id, made));
            wake();
            Ok(())
        };
        if let To::Window(window) = self.to {
            let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| made(result.and_then(|()| controller.ok_or_else(Error::empty)))));
            let frame = self.frame.insert(Frame::new(window)?);
            return unsafe { edge.CreateCoreWebView2Controller(frame.0, &done) };
        }
        let done = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(move |result, controller| {
            made(result.and_then(|()| controller.ok_or_else(Error::empty)?.cast()))
        }));
        // Seen through from the start: otherwise the white of an empty page comes first at times.
        let clear = || unsafe {
            let edge: ICoreWebView2Environment10 = edge.cast()?;
            let options = edge.CreateCoreWebView2ControllerOptions()?;
            options.cast::<ICoreWebView2ControllerOptions3>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR::default())?;
            edge.CreateCoreWebView2CompositionControllerWithOptions(hidden, &options, &done)
        };
        // Older engines cannot.
        clear().or_else(|_| unsafe { edge.CreateCoreWebView2CompositionController(hidden, &done) })
    }

    /// Makes the page in what the engine has made for it.
    fn view(&mut self, id: u64, controller: ICoreWebView2Controller, compositor: &Compositor, news: &Told) -> Result<View> {
        let address = address(&self.site.at).map_err(|why| Error::new(ERROR_FILE_NOT_FOUND.to_hresult(), why))?;
        let web = unsafe { controller.CoreWebView2()? };
        let mut view = View { controller, web, easel: None, there: false, again: None };
        unsafe {
            if let To::Pictures(gpu) = &self.to {
                let easel = Easel::new(gpu, compositor, self.site.size, self.every())?;
                view.controller.cast::<ICoreWebView2CompositionController>()?.SetRootVisualTarget(&easel.page)?;
                let controller: ICoreWebView2Controller3 = view.controller.cast()?;
                controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR::default())?;
                // A pixel of the page is one of the picture, whatever the displays are set to.
                controller.SetShouldDetectMonitorScaleChanges(false)?;
                controller.SetRasterizationScale(1.0)?;
                controller.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
                controller.SetBounds(RECT { left: 0, top: 0, right: self.site.size.0 as i32, bottom: self.site.size.1 as i32 })?;
                view.easel = Some(easel);
            }
            view.controller.SetIsVisible(self.seen.shown && self.seen.looked)?;
            view.web.cast::<ICoreWebView2_8>()?.SetIsMuted(self.site.mute)?;
            guard(&view.web, matches!(self.site.at, At::File(_)).then(|| address.clone()), view.easel.is_none())?;
            listen(&view.web, id, news)?;
            if !self.site.css.trim().is_empty() {
                view.web.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(dressed(&self.site.css)), None)?;
            }
            if let Some(easel) = &view.easel {
                easel.session.StartCapture()?;
            }
            view.web.Navigate(&HSTRING::from(address))?;
        }
        Ok(view)
    }

    fn every(&self) -> Duration {
        Duration::from_secs(1) / self.site.fps.max(1)
    }

    fn next(&self) -> Option<Instant> {
        match &self.state {
            State::Shut(until) => until.filter(|_| self.is_wanted()),
            State::There(View { again: Some(again), .. }) => Some(*again),
            State::There(View { easel: Some(_), .. }) if self.seen.shown && self.seen.looked => Some(self.due),
            _ => None,
        }
    }

    /// Takes its picture, if it is time for one.
    fn look(&mut self, now: Instant) {
        let every = self.every();
        let State::There(view) = &mut self.state else { return };
        if let Some(again) = &mut view.again {
            if *again <= now {
                *again = now + AGAIN;
                _ = unsafe { view.web.Reload() };
            }
            return;
        }
        if self.due > now || !(self.seen.shown && self.seen.looked) {
            return;
        }
        // One that is late does not catch up.
        self.due = (self.due + every).max(now);
        let (Some(easel), To::Pictures(gpu)) = (&mut view.easel, &self.to) else { return };
        if let Some(Ok(picture)) = easel.take(gpu, &mut self.pool, self.site.size) {
            // What comes before the page itself is nothing.
            if view.there {
                self.face.lock().unwrap().picture = Some(picture);
            }
        }
    }
}

impl Easel {
    fn new(gpu: &Gpu, compositor: &Compositor, (wide, high): Size, every: Duration) -> Result<Self> {
        let size = Vector2 { X: wide as f32, Y: high as f32 };
        // All of the first is captured. The page has one inside it.
        let [whole, page] = [compositor.CreateContainerVisual()?, compositor.CreateContainerVisual()?];
        whole.SetSize(size)?;
        page.SetSize(size)?;
        whole.Children()?.InsertAtTop(&page)?;
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&gpu.device().cast::<IDXGIDevice>()?)? }.cast()?;
        let item = GraphicsCaptureItem::CreateFromVisual(&whole)?;
        let frames = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, item.Size()?)?;
        let session = frames.CreateCaptureSession(&item)?;
        // Otherwise there are at most 60 a second, and one that is a little early is left out.
        _ = session.SetMinUpdateInterval(TimeSpan::from(every / 2));
        Ok(Self { whole, page, frames, session, odd: false })
    }

    /// The latest picture, and asks for the next.
    fn take(&mut self, gpu: &Gpu, pool: &mut Pool, size: Size) -> Option<Result<Picture>> {
        let latest = std::iter::from_fn(|| self.frames.TryGetNextFrame().ok()).last();
        let picture = latest.map(|frame| {
            let texture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
            // It goes back to the few there are for this.
            let canvas = pool.canvas(gpu, size, false)?;
            unsafe { gpu.context().CopySubresourceRegion(&canvas.picture.texture, 0, 0, 0, 0, &texture, 0, None) };
            frame.Close()?;
            Ok(canvas.picture)
        });
        // Windows sees no change of what another process draws, only of what this one does: so much that
        // nobody sees it.
        self.odd = !self.odd;
        _ = self.whole.SetOpacity(if self.odd { 1.0 } else { 0.999 });
        picture
    }
}

/// Tells what happens to a page.
unsafe fn listen(web: &ICoreWebView2, id: u64, news: &Told) -> Result<()> {
    let tell = |news: &Told| {
        let news = news.clone();
        move |what: News| {
            news.borrow_mut().push_back(what);
            wake();
        }
    };
    let mut token = 0;
    let told = tell(news);
    let loading = ContentLoadingEventHandler::create(Box::new(move |_, args| {
        let mut error = BOOL::default();
        args.map_or(Ok(()), |args| unsafe { args.IsErrorPage(&mut error) })?;
        if !error.as_bool() {
            told(News::Loaded(id));
        }
        Ok(())
    }));
    let told = tell(news);
    let done = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let (mut good, mut status) = (BOOL::default(), COREWEBVIEW2_WEB_ERROR_STATUS::default());
        unsafe {
            args.IsSuccess(&mut good)?;
            args.WebErrorStatus(&mut status)?;
        }
        // Canceled: it gave way to another, or may not go there.
        if !good.as_bool() && status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
            told(News::Failed(id, why_not(status)));
        }
        Ok(())
    }));
    let told = tell(news);
    let ended = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        args.map_or(Ok(()), |args| unsafe { args.ProcessFailedKind(&mut kind) })?;
        // The engine starts its other processes again by itself.
        match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => told(News::Crashed(id, true)),
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => told(News::Crashed(id, false)),
            _ => {}
        }
        Ok(())
    }));
    unsafe {
        web.add_ContentLoading(&loading, &mut token)?;
        web.add_NavigationCompleted(&done, &mut token)?;
        web.add_ProcessFailed(&ended, &mut token)
    }
}

/// Keeps a page to showing and playing. `home` is its address if it is a file. One in a dock may also ask the
/// user things, and its links open in the user's own browser.
unsafe fn guard(web: &ICoreWebView2, home: Option<String>, dock: bool) -> Result<()> {
    unsafe {
        let settings = web.Settings()?;
        settings.SetAreDefaultScriptDialogsEnabled(dock)?;
        settings.SetAreDefaultContextMenusEnabled(dock)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        let more: ICoreWebView2Settings4 = settings.cast()?;
        more.SetIsPasswordAutosaveEnabled(false)?;
        more.SetIsGeneralAutofillEnabled(false)?;
        // Microsoft would be asked about each address, and that of an alert is a secret.
        if !dock && let Ok(more) = settings.cast::<ICoreWebView2Settings8>() {
            more.SetIsReputationCheckingRequired(false)?;
        }
        let mut token = 0;
        let own = home.clone();
        let going = NavigationStartingEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut to = PWSTR::null();
            args.Uri(&mut to)?;
            if may_go(&take_pwstr(to), own.as_deref()) { Ok(()) } else { args.SetCancel(true) }
        }));
        web.add_NavigationStarting(&going, &mut token)?;
        // Pictures, frames, and all else that a page of a file gets. The engine gives none to one of the web.
        let edge = web.cast::<ICoreWebView2_2>()?.Environment()?;
        let asking = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut to = PWSTR::null();
            args.Request()?.Uri(&mut to)?;
            if may_go(&take_pwstr(to), home.as_deref()) { Ok(()) } else { args.SetResponse(&edge.CreateWebResourceResponse(None, 403, w!("No"), w!(""))?) }
        }));
        web.add_WebResourceRequested(&asking, &mut token)?;
        web.cast::<ICoreWebView2_22>()?.AddWebResourceRequestedFilterWithRequestSourceKinds(w!("file:*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)?;
        let window = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            args.SetHandled(true)?;
            let (mut to, mut clicked) = (PWSTR::null(), BOOL::default());
            args.Uri(&mut to)?;
            args.IsUserInitiated(&mut clicked)?;
            let to = take_pwstr(to);
            if dock && clicked.as_bool() {
                open_address(&to);
            }
            Ok(())
        }));
        web.add_NewWindowRequested(&window, &mut token)?;
        let asks = PermissionRequestedEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |a| a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))));
        web.add_PermissionRequested(&asks, &mut token)?;
        let saves = DownloadStartingEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |a| a.SetCancel(true))));
        web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(&saves, &mut token)?;
        let signs_in = BasicAuthenticationRequestedEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |a| a.SetCancel(true))));
        web.cast::<ICoreWebView2_10>()?.add_BasicAuthenticationRequested(&signs_in, &mut token)?;
        let program = LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |a| a.SetCancel(true))));
        web.cast::<ICoreWebView2_18>()?.add_LaunchingExternalUriScheme(&program, &mut token)
    }
}

/// Opens an address of the web, and nothing else, in the user's own browser.
pub fn open_address(address: &str) {
    if ["https://", "http://"].iter().any(|scheme| address.get(..scheme.len()).is_some_and(|a| a.eq_ignore_ascii_case(scheme))) {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(address), None, None, SW_SHOWNORMAL) };
    }
}

/// Whether others in between can read what is sent to this address and comes from there.
pub fn is_open_to_others(address: &str) -> bool {
    let Some((scheme, rest)) = address.trim().split_once("://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
    let name = host.strip_prefix('[').and_then(|h| h.split(']').next()).unwrap_or(host.split(':').next().unwrap_or(""));
    scheme.eq_ignore_ascii_case("http") && !(name.eq_ignore_ascii_case("localhost") || name.starts_with("127.") || name == "::1")
}

/// Where a page is, as the engine wants it, or why it is nowhere.
fn address(at: &At) -> std::result::Result<String, String> {
    match at {
        At::File(file) => {
            if !file.is_file() {
                return Err(format!("There is no file {}", file.display()));
            }
            let (mut text, mut long) = ([0; 2084], 2084);
            unsafe { UrlCreateFromPathW(&HSTRING::from(file.as_path()), PWSTR(text.as_mut_ptr()), &mut long, 0) }.map_err(|e| say(&e))?;
            Ok(String::from_utf16_lossy(&text[..long as usize]))
        }
        At::Web(address) => match address.trim() {
            "" => Err(String::new()),
            address => match address.split_once("://") {
                None => Ok(format!("https://{address}")),
                Some((scheme, _)) if ["http", "https"].iter().any(|s| scheme.eq_ignore_ascii_case(s)) => Ok(address.into()),
                Some(_) => Err("The address has to begin with https://".into()),
            },
        },
    }
}

/// The computer that a file's address leads to: nothing for this one, and an error if it is no such address.
fn computer(address: &str) -> std::result::Result<Option<&str>, ()> {
    let path = address.strip_prefix("file://").ok_or(())?;
    match path.split('/').next().unwrap_or("") {
        "" => match path.as_bytes() {
            [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => Ok(None),
            _ => Err(()),
        },
        name => Ok(Some(name)),
    }
}

/// Whether a page may go there or get something from there. `home`: where it is, if it is a file. To get a file
/// from another computer, Windows would sign in there with the user's name and password.
fn may_go(address: &str, home: Option<&str>) -> bool {
    match address.split_once(':').map_or("", |(scheme, _)| scheme) {
        "https" | "http" | "about" => true,
        "file" => home.is_some_and(|home| computer(address).is_ok_and(|there| there.is_none() || Ok(there) == computer(home))),
        _ => false,
    }
}

fn why_not(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> String {
    match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
        | COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED
        | COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET => "The page cannot be reached.".into(),
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID => "The page cannot prove whose it is, so it was not opened.".into(),
        status => format!("The page did not load (error {}).", status.0),
    }
}

/// A text as JavaScript and JSON have it.
fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            // Also the two that end a line in older engines.
            c if c < ' ' || matches!(c, '\u{2028}' | '\u{2029}') => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Puts this style over the page's own; not over those of its frames.
fn dressed(css: &str) -> String {
    format!("if (window === top) {{ const sheet = new CSSStyleSheet(); sheet.replaceSync({}); document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet]; }}", quoted(css))
}

impl Touch {
    /// What the engine is told: names and values of its DevTools.
    fn calls(&self) -> Vec<(&'static str, String)> {
        let mouse = |kind: &str, x: f32, y: f32, more: &str| vec![("Input.dispatchMouseEvent", format!("{{\"type\":\"{kind}\",\"x\":{x:.1},\"y\":{y:.1}{more}}}"))];
        let name = |button: &u8| ["left", "middle", "right"][usize::from(*button).min(2)];
        match self {
            Self::Move(x, y) => mouse("mouseMoved", *x, *y, ""),
            Self::Press(x, y, button, count) => mouse("mousePressed", *x, *y, &format!(",\"button\":\"{}\",\"clickCount\":{count}", name(button))),
            Self::Release(x, y, button, count) => mouse("mouseReleased", *x, *y, &format!(",\"button\":\"{}\",\"clickCount\":{count}", name(button))),
            Self::Wheel(x, y, right, down) => mouse("mouseWheel", *x, *y, &format!(",\"deltaX\":{right:.1},\"deltaY\":{down:.1}")),
            Self::Write(text) => vec![("Input.insertText", format!("{{\"text\":{}}}", quoted(text)))],
            Self::Key { name, key, down, shift, ctrl, alt } => {
                let held = u8::from(*alt) | u8::from(*ctrl) << 1 | u8::from(*shift) << 3;
                // Enter is a letter too: without it nothing is sent off.
                let text = if *down && *key == 0x0D { ",\"text\":\"\\r\"" } else { "" };
                let kind = if !down { "keyUp" } else if text.is_empty() { "rawKeyDown" } else { "keyDown" };
                vec![("Input.dispatchKeyEvent", format!("{{\"type\":\"{kind}\",\"key\":{},\"windowsVirtualKeyCode\":{key},\"nativeVirtualKeyCode\":{key},\"modifiers\":{held}{text}}}", quoted(name)))]
            }
        }
    }
}

/// Whether the engine is there at all.
pub fn is_there() -> bool {
    let mut version = PWSTR::null();
    unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) }.is_ok() && !take_pwstr(version).is_empty()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// A page in a file, for as long as this is kept.
    struct Written(PathBuf);

    impl Written {
        fn new(name: &str, page: &str) -> Self {
            let file = std::env::temp_dir().join(format!("rusty-win page {} {name}.html", std::process::id()));
            std::fs::write(&file, format!("<!doctype html><meta charset=utf-8>{page}")).unwrap();
            Self(file)
        }

        fn site(&self) -> Site {
            Site { at: At::File(self.0.clone()), size: (64, 64), fps: 30, css: String::new(), mute: true, close: false, refresh: false }
        }
    }

    impl Drop for Written {
        fn drop(&mut self) {
            _ = std::fs::remove_file(&self.0);
        }
    }

    /// The engine with a folder of its own, which goes with it.
    struct Test {
        gpu: Gpu,
        pages: Pages,
        folder: PathBuf,
    }

    const ON: Seen = Seen { shown: true, on_air: true, looked: true };
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const RED: [u8; 4] = [0, 0, 255, 255];

    impl Test {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("rusty-win-pages-{}-{name}", std::process::id()));
            Self { gpu: Gpu::new().unwrap(), pages: Pages::start(folder.clone()), folder }
        }

        fn open(&self, site: Site) -> Page {
            let page = self.pages.open(&self.gpu, site);
            page.seen(ON);
            page
        }

        /// The pixels, blue first, at a quarter, half and three quarters of the middle row.
        fn look(&self, page: &Page) -> Option<[[u8; 4]; 3]> {
            let picture = page.picture()?;
            let (wide, high) = (picture.size.0 as usize, picture.size.1 as usize);
            Some(self.gpu.read_texture(&picture.texture, |data, pitch, _| [1, 2, 3].map(|n| data[high / 2 * pitch + wide * n / 4 * 4..][..4].try_into().unwrap())).unwrap())
        }

        fn until(&self, page: &Page, what: &str, is: impl Fn(Option<[[u8; 4]; 3]>, Option<String>) -> bool) {
            let until = Instant::now() + Duration::from_secs(20);
            while !is(self.look(page), page.trouble()) {
                assert!(Instant::now() < until, "{what}: {:?} {:?}", self.look(page), page.trouble());
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn shows(&self, page: &Page, color: [u8; 4]) {
            self.until(page, "its colour", |look, _| look.is_some_and(|l| l[0] == color));
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            // The engine's processes have it open for a moment longer.
            let (nothing, folder) = (Pages::start(PathBuf::new()), self.folder.clone());
            self.pages = nothing;
            for _ in 0..100 {
                if !folder.exists() || std::fs::remove_dir_all(&folder).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    #[test]
    fn only_the_web_and_a_chosen_file_are_opened() {
        let web = |text: &str| address(&At::Web(text.into()));
        assert_eq!(web(" example.com/a?b=c "), Ok("https://example.com/a?b=c".into()));
        assert_eq!(web("HTTP://127.0.0.1:80/"), Ok("HTTP://127.0.0.1:80/".into()));
        for bad in ["", "  ", "file:///C:/Windows/win.ini", "ms-settings://x", "javascript://x"] {
            assert!(web(bad).is_err(), "{bad}");
        }
        let file = Written::new("ñ 100%#", "");
        let home = address(&At::File(file.0.clone())).unwrap();
        assert!(home.starts_with("file:///") && ["%20", "%25", "%23"].iter().all(|c| home.contains(c)), "{home}");
        assert!(address(&At::File("C:/none.html".into())).is_err());
        for (to, from_web, from_file) in [("https://a.b/", true, true), ("about:blank", true, true), ("file:///C:/a", false, true), ("edge://crash", false, false), ("ms-word:x", false, false), ("", false, false)] {
            assert_eq!((may_go(to, None), may_go(to, Some(&home))), (from_web, from_file), "{to}");
        }
        for other in ["file://server/share/a", "file:////server/share/a", "file:///share/a", "file:/a", "file:///\\\\server\\a"] {
            assert!(!may_go(other, Some(&home)), "{other}");
        }
        // But for the one that the user's own page is on.
        let there = Some("file://nas/pages/a.html");
        assert_eq!(["file://nas/b.png", "file:///C:/b.png", "file://server/b.png"].map(|a| may_go(a, there)), [true, true, false]);
    }

    #[test]
    fn it_is_known_what_others_can_read() {
        for open in ["http://a.b/c", " HTTP://a.b:80", "http://localhost@a.b/", "http://localhost.a.b"] {
            assert!(is_open_to_others(open), "{open}");
        }
        for own in ["https://a.b", "a.b", "http://localhost:8080/a", "http://127.0.0.1/", "http://[::1]:80/a", ""] {
            assert!(!is_open_to_others(own), "{own}");
        }
    }

    #[test]
    fn a_style_stays_a_text() {
        assert_eq!(quoted("a\"b\\c\n\u{2028}é"), "\"a\\\"b\\\\c\\u000a\\u2028é\"");
        let calls = Touch::Write("\"}, {".into()).calls();
        assert_eq!(calls, [("Input.insertText", "{\"text\":\"\\\"}, {\"}".to_owned())]);
    }

    #[test]
    fn a_page_that_is_not_there_says_so_without_the_engine() {
        let test = Test::new("none");
        let missing = test.open(Site { at: At::File("C:/none.html".into()), ..Written::new("none", "").site() });
        test.until(&missing, "why", |_, why| why.is_some_and(|w| w.contains("none.html")));
        let empty = test.open(Site { at: At::Web(String::new()), ..Written::new("none", "").site() });
        test.until(&empty, "nothing is wrong yet", |_, why| why.as_deref() == Some(""));
        assert!(!test.folder.exists());
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn a_page_is_seen_through_and_moves_at_its_pace() {
        // Half a green one, nothing, and one that changes with each picture of the page.
        let file = Written::new("pace", "<style>div{position:fixed;top:0;height:100%;width:25%}</style><div style='left:12%;background:rgba(0,255,0,.5)'></div>\
            <div id=n style='left:62%'></div><script>let n=0;(function f(){n=(n+8)%256;document.getElementById('n').style.background=`rgb(${n},0,255)`;requestAnimationFrame(f)})()</script>");
        let test = Test::new("pace");
        let page = test.open(Site { size: (640, 360), fps: 60, ..file.site() });
        test.until(&page, "all of it", |look, _| look.is_some_and(|l| l[2][3] == 255));
        let look = test.look(&page).unwrap();
        assert_eq!((look[0], look[1], look[2][0]), ([0, 128, 0, 128], [0; 4], 255));
        let count = |page: &Page| {
            let (until, mut last, mut new) = (Instant::now() + Duration::from_secs(2), None, 0);
            while Instant::now() < until {
                let look = test.look(page).map(|l| l[2]);
                new += u32::from(look != last);
                last = look;
                std::thread::sleep(Duration::from_millis(3));
            }
            new
        };
        let new = count(&page);
        assert!((90..=130).contains(&new), "{new} in 2 s");
        page.seen(Seen { looked: false, ..ON });
        std::thread::sleep(Duration::from_millis(200));
        assert!(count(&page) <= 1, "it rests while nobody looks, and its last picture stays");
        page.seen(ON);
        assert!(count(&page) > 60);
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn nothing_is_seen_before_the_page_is() {
        let file = Written::new("first", "<div style='position:fixed;top:0;left:0;width:40%;height:100%;background:rgb(0,255,0)'>");
        let test = Test::new("first");
        for round in 0..15 {
            let page = test.open(Site { fps: 60, ..file.site() });
            test.until(&page, "the page", |look, _| {
                look.is_some_and(|look| {
                    assert_eq!(look[1..], [[0; 4]; 2], "round {round}");
                    look[0] == GREEN
                })
            });
        }
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn a_page_gets_no_camera_and_asks_and_saves_nothing() {
        // Green once all of it was refused, and nothing waits for an answer.
        let file = Written::new("guard", "<body><script>onload=async()=>{\
            alert('hello');const said=[confirm('?')===false,prompt('?')===null,window.open('about:blank')===null];\
            said.push(await new Promise(r=>navigator.geolocation.getCurrentPosition(()=>r(false),e=>r(e.code===1))));\
            said.push(await navigator.mediaDevices.getUserMedia({audio:true}).then(()=>false,e=>e.name!=='AbortError'));\
            said.push(await Notification.requestPermission()==='denied');\
            const a=document.createElement('a');a.href=URL.createObjectURL(new Blob(['x']));a.download='rusty-win-page.txt';document.body.append(a);a.click();\
            location.href='ms-settings:about';\
            setTimeout(()=>{document.body.style.background=said.every(x=>x)?'rgb(0,255,0)':'rgb('+said.map(x=>x?1:0).join('')+',0,0)'},500)}</script>");
        let test = Test::new("guard");
        // The user's own style is there too, and gives way to what the page sets on itself.
        let page = test.open(Site { css: "body{background:rgb(255,0,0)}".into(), ..file.site() });
        test.until(&page, "the answers", |look, _| look.is_some_and(|l| l[0][3] == 255 && l[0] != RED));
        assert_eq!(test.look(&page).unwrap()[0], GREEN);
        assert!(!Path::new(&std::env::var("USERPROFILE").unwrap()).join("Downloads/rusty-win-page.txt").exists());
    }

    /// The files in a folder and below it that have one of these in them.
    fn holders(folder: &Path, words: &[Vec<u8>]) -> Vec<PathBuf> {
        std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).flat_map(|at| {
            let named = words.iter().any(|w| at.to_string_lossy().as_bytes().windows(w.len()).any(|p| p == w));
            let holds = named || std::fs::read(&at).is_ok_and(|all| words.iter().any(|w| all.windows(w.len()).any(|p| p == w)));
            if at.is_dir() { holders(&at, words) } else { holds.then_some(at).into_iter().collect() }
        }).collect()
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn the_address_of_a_page_is_not_kept() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut one in server.incoming().flatten() {
                let mut asked = [0; 4096];
                _ = one.read(&mut asked);
                let page = "<body style='background:rgb(0,255,0)'><script>localStorage.setItem('kept','indeed')</script>";
                _ = write!(one, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: max-age=9999\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
            }
        });
        let test = Test::new("kept");
        let secret = "Qx7ZsecretWord93";
        let site = Site { at: At::Web(format!("http://127.0.0.1:{port}/alert/{secret}?token={secret}")), ..Written::new("kept", "").site() };
        let page = test.open(site);
        test.shows(&page, GREEN);
        std::thread::sleep(Duration::from_secs(3));
        drop(page);
        std::thread::sleep(Duration::from_secs(4));
        let has = |word: &str| holders(&test.folder, &[word.as_bytes().to_vec(), word.encode_utf16().flat_map(u16::to_le_bytes).collect()]);
        assert_eq!(has(secret), Vec::<PathBuf>::new());
        assert!(!has("indeed").is_empty(), "what the page itself keeps stays");
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn a_page_of_a_file_asks_no_other_computer() {
        let test = Test::new("other");
        let (own, there) = (std::env::temp_dir().join(format!("rusty-win-{}-page.bmp", std::process::id())), Written::new("other", "<body style='background:rgb(0,0,255)'>"));
        // A blue picture of one pixel.
        let mut bmp = b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x01\0\0\0\x01\0\0\0\x01\0\x18\0".to_vec();
        bmp.extend([0; 24]);
        bmp.extend([255, 0, 0, 0]);
        std::fs::write(&own, bmp).unwrap();
        // This computer, as another one would be.
        let far = |file: &Path| {
            let path = file.to_str().unwrap().replace('\\', "/").replacen(':', "$", 1);
            assert!(Path::new(&format!("//127.0.0.1/{path}")).exists(), "Windows shares its drives with its administrators");
            format!("file://127.0.0.1/{}", path.replace(' ', "%20"))
        };
        let (picture, page) = (far(&own), far(&there.0));
        let parts = Written::new("parts", &format!("<style>img,iframe,div{{position:fixed;top:0;width:8px;height:64px;border:0}}</style><body style='background:rgb(255,0,0)'>\
            <img src='{picture}' alt='' style='left:12px'><iframe src='{page}' style='left:28px'></iframe><div style='left:44px;background:url({picture})'></div>\
            <img id=own src='{}' style='left:0'><script>onload=()=>own.naturalWidth&&setTimeout(()=>document.body.style.background='rgb(0,255,0)',300)</script>", address(&At::File(own.clone())).unwrap()));
        let opened = test.open(parts.site());
        // It turns green once its own picture is there.
        test.until(&opened, "all of it", |look, _| look.is_some_and(|l| l[0][1] == 255 || l[2][1] == 255 || l.contains(&BLUE)));
        assert!(!test.look(&opened).unwrap().contains(&BLUE), "{:?}", test.look(&opened));
        let goes = Written::new("goes", &format!("<body style='background:rgb(255,0,0)'><script>setTimeout(()=>location.href='{page}',100)</script>"));
        let opened = test.open(goes.site());
        test.shows(&opened, RED);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(test.look(&opened).unwrap()[0], RED);
        std::fs::remove_file(own).unwrap();
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn a_page_is_loaded_again_or_closed_as_it_is_seen() {
        let file = Written::new("reload", "<body style='margin:0;height:100vh'><script>document.body.style.background=performance.getEntriesByType('navigation')[0].type=='reload'?'rgb(0,255,0)':'rgb(0,0,255)'</script>");
        let test = Test::new("reload");
        let page = test.pages.open(&test.gpu, Site { refresh: true, ..file.site() });
        // Somebody edits its scene, which is no reason.
        page.seen(Seen { on_air: false, ..ON });
        test.shows(&page, BLUE);
        page.seen(ON);
        test.shows(&page, GREEN);
        let closes = test.open(Site { close: true, ..file.site() });
        test.shows(&closes, BLUE);
        closes.seen(Seen::default());
        test.until(&closes, "it is closed", |look, _| look.is_none());
        closes.seen(ON);
        test.shows(&closes, BLUE);
        closes.refresh();
        test.shows(&closes, GREEN);
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn a_page_that_crashes_or_is_not_there_comes_back() {
        let file = Written::new("crash", "<body style='background:rgb(0,0,255)'>");
        let test = Test::new("crash");
        let page = test.open(file.site());
        test.shows(&page, BLUE);
        for call in ["Page.crash", "Browser.crash"] {
            test.pages.order(Order::Call(page.id, call));
            test.until(&page, "it says so", |look, why| look.is_none() && why.is_some());
            let since = Instant::now();
            test.shows(&page, BLUE);
            assert!(since.elapsed() > SOON / 2 && page.trouble().is_none(), "not at once, or it would never rest");
        }
        std::fs::remove_file(&file.0).unwrap();
        page.refresh();
        test.until(&page, "why it is not there", |_, why| why.is_some());
        std::fs::write(&file.0, "<body style='background:rgb(0,0,255)'>").unwrap();
        test.shows(&page, BLUE);
    }

    #[test]
    #[ignore = "starts the engine of Edge"]
    fn a_page_can_be_clicked_and_written_into() {
        let file = Written::new("touch", "<body style='margin:0;background:rgb(255,0,0)'><input id=i style='position:fixed;left:0;top:0;width:20px;height:20px;opacity:0'>\
            <form onsubmit='document.body.style.background=i.value==`hi \"you\"`?`rgb(0,255,0)`:`rgb(0,0,255)`;return false'></form><script>i.form||i.addEventListener('keydown',e=>e.key=='Enter'&&document.forms[0].requestSubmit())</script>");
        let test = Test::new("touch");
        let page = test.open(file.site());
        test.shows(&page, RED);
        for touch in [Touch::Move(10.0, 10.0), Touch::Press(10.0, 10.0, 0, 1), Touch::Release(10.0, 10.0, 0, 1), Touch::Write("hi \"you\"".into())] {
            page.touch(touch);
        }
        let key = |down| Touch::Key { name: "Enter", key: 0x0D, down, shift: false, ctrl: false, alt: false };
        page.touch(key(true));
        page.touch(key(false));
        test.shows(&page, GREEN);
    }

    #[test]
    #[ignore = "starts the engine of Edge, and opens a window beside all displays"]
    fn a_page_in_a_window_keeps_its_place() {
        use windows::Win32::Graphics::Gdi::{GetWindowRgn, PtInRegion};
        let main = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP, -9000, -9000, 600, 400, None, None, None, None) }.unwrap();
        _ = unsafe { ShowWindow(main, SW_SHOWNOACTIVATE) };
        let (file, test) = (Written::new("window", "<body style='background:blue'>"), Test::new("window"));
        let page = test.pages.dock(main.0 as isize, file.site());
        let child = || unsafe { GetWindow(main, GW_CHILD) }.ok().filter(|child| unsafe { IsWindowVisible(*child) }.as_bool());
        // The window answers what that of the page asks it, as the main one does.
        let wait = |what: &str, is: &dyn Fn() -> bool| {
            let until = Instant::now() + Duration::from_secs(20);
            while !is() {
                assert!(Instant::now() < until, "{what}");
                let mut message = MSG::default();
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&message) };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        page.place(&Place { at: [100, 50, 300, 200], over: vec![[350, 40, 80, 60]] });
        wait("it is shown", &|| child().is_some());
        let mut rect = RECT::default();
        unsafe { GetWindowRect(child().unwrap(), &mut rect).unwrap() };
        assert_eq!(rect, RECT { left: -8900, top: -8950, right: -8600, bottom: -8750 });
        let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
        unsafe { GetWindowRgn(child().unwrap(), region) };
        let there = [(10, 10), (249, 10), (251, 10), (299, 49), (299, 51)].map(|(x, y)| unsafe { PtInRegion(region, x, y) }.as_bool());
        assert_eq!(there, [true, true, false, false, true], "what is over it is left out");
        test.pages.order(Order::Call(page.id, "Page.crash"));
        wait("nothing is seen of it", &|| child().is_none());
        wait("it comes back", &|| child().is_some());
        drop(page);
        wait("it is closed", &|| unsafe { GetWindow(main, GW_CHILD) }.is_err());
        unsafe {
            _ = DeleteObject(region.into());
            DestroyWindow(main).unwrap();
        }
    }
}
