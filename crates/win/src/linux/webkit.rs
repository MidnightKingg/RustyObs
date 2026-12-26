//! The other side of `page`: the process that has WebKitGTK. It does what it is told, a line at a time, until nobody is
//! there any more: <https://webkitgtk.org/reference/webkit2gtk/stable>
//!
//! WebKitGTK is only loaded here, so Umbercast also starts where it is missing.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, BufReader, Write};
use std::mem;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::shape::SK;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, InputFocus, Rectangle, WindowClass};

use crate::desk;
use crate::page::{Ask, Begin, Cookie, Opening, Tell, may_go};
use crate::site::{Place, Touch, dressed};

type Ptr = *mut c_void;
type Text = *const c_char;
/// What GTK calls yes and no.
type Bool = c_int;

/// The functions of GTK, of what belongs to it, and of WebKitGTK.
macro_rules! library {
    ($($name:ident($($arg:tt)*) $(-> $out:ty)?;)*) => {
        struct Library { $($name: unsafe extern "C" fn($($arg)*) $(-> $out)?,)* }

        impl Library {
            /// Nothing if one of them is missing.
            unsafe fn of(all: Ptr) -> Option<Self> {
                Some(Self { $($name: unsafe {
                    let found = libc::dlsym(all, concat!(stringify!($name), "\0").as_ptr().cast());
                    if found.is_null() {
                        return None;
                    }
                    mem::transmute::<Ptr, unsafe extern "C" fn($($arg)*) $(-> $out)?>(found)
                },)* })
            }
        }
    };
}

library! {
    cairo_create(Ptr) -> Ptr;
    cairo_image_surface_create_for_data(*mut u8, c_int, c_int, c_int, c_int) -> Ptr;
    cairo_paint(Ptr);
    cairo_restore(Ptr);
    cairo_save(Ptr);
    cairo_destroy(Ptr);
    cairo_set_operator(Ptr, c_int);
    cairo_surface_destroy(Ptr);
    cairo_surface_flush(Ptr);
    g_date_time_new_from_unix_utc(i64) -> Ptr;
    g_date_time_to_unix(Ptr) -> i64;
    g_date_time_unref(Ptr);
    g_idle_add_full(c_int, extern "C" fn(usize) -> Bool, usize, Ptr) -> u32;
    g_list_append(*mut List, Ptr) -> *mut List;
    g_list_free(*mut List);
    g_main_context_iteration(Ptr, Bool) -> Bool;
    g_object_get(Ptr, Text, ...);
    g_object_new(usize, Text, ...) -> Ptr;
    g_object_set(Ptr, Text, ...);
    g_object_unref(Ptr);
    g_set_prgname(Text);
    g_signal_connect_data(Ptr, Text, Ptr, usize, Ptr, c_int) -> u64;
    g_source_remove(u32) -> Bool;
    g_timeout_add(u32, extern "C" fn(usize) -> Bool, usize) -> u32;
    gdk_display_get_default() -> Ptr;
    gdk_display_get_default_seat(Ptr) -> Ptr;
    gdk_display_sync(Ptr);
    gdk_event_free(Ptr);
    gdk_event_new(c_int) -> Ptr;
    gdk_event_set_device(Ptr, Ptr);
    gdk_seat_get_keyboard(Ptr) -> Ptr;
    gdk_seat_get_pointer(Ptr) -> Ptr;
    gdk_x11_window_get_xid(Ptr) -> u64;
    gdk_x11_window_set_frame_sync_enabled(Ptr, Bool);
    g_object_ref(Ptr) -> Ptr;
    gtk_container_add(Ptr, Ptr);
    gtk_init_check(Ptr, Ptr) -> Bool;
    gtk_main();
    gtk_settings_get_default() -> Ptr;
    gtk_widget_destroy(Ptr);
    gtk_widget_draw(Ptr, Ptr);
    gtk_widget_event(Ptr, Ptr) -> Bool;
    gtk_widget_get_mapped(Ptr) -> Bool;
    gtk_widget_get_window(Ptr) -> Ptr;
    gtk_widget_grab_focus(Ptr);
    gtk_widget_hide(Ptr);
    gtk_widget_realize(Ptr);
    gtk_widget_send_focus_change(Ptr, Ptr) -> Bool;
    gtk_widget_set_size_request(Ptr, c_int, c_int);
    gtk_widget_show(Ptr);
    gtk_window_move(Ptr, c_int, c_int);
    gtk_window_new(c_int) -> Ptr;
    gtk_window_resize(Ptr, c_int, c_int);
    soup_cookie_free(Ptr);
    soup_cookie_get_domain(Ptr) -> Text;
    soup_cookie_get_expires(Ptr) -> Ptr;
    soup_cookie_get_http_only(Ptr) -> Bool;
    soup_cookie_get_name(Ptr) -> Text;
    soup_cookie_get_path(Ptr) -> Text;
    soup_cookie_get_same_site_policy(Ptr) -> c_int;
    soup_cookie_get_secure(Ptr) -> Bool;
    soup_cookie_get_value(Ptr) -> Text;
    soup_cookie_new(Text, Text, Text, Text, c_int) -> Ptr;
    soup_cookie_set_expires(Ptr, Ptr);
    soup_cookie_set_http_only(Ptr, Bool);
    soup_cookie_set_same_site_policy(Ptr, c_int);
    soup_cookie_set_secure(Ptr, Bool);
    webkit_authentication_request_cancel(Ptr);
    webkit_cookie_manager_get_all_cookies(Ptr, Ptr, extern "C" fn(Ptr, Ptr, usize), usize);
    webkit_cookie_manager_get_all_cookies_finish(Ptr, Ptr, Ptr) -> *mut List;
    webkit_cookie_manager_replace_cookies(Ptr, *mut List, Ptr, extern "C" fn(Ptr, Ptr, usize), usize);
    webkit_download_cancel(Ptr);
    webkit_file_chooser_request_cancel(Ptr);
    webkit_navigation_action_get_request(Ptr) -> Ptr;
    webkit_navigation_action_is_user_gesture(Ptr) -> Bool;
    webkit_navigation_policy_decision_get_navigation_action(Ptr) -> Ptr;
    webkit_network_error_quark() -> u32;
    webkit_option_menu_close(Ptr);
    webkit_permission_request_deny(Ptr);
    webkit_policy_decision_ignore(Ptr);
    webkit_policy_error_quark() -> u32;
    webkit_response_policy_decision_is_mime_type_supported(Ptr) -> Bool;
    webkit_script_dialog_confirm_set_confirmed(Ptr, Bool);
    webkit_script_dialog_get_dialog_type(Ptr) -> c_int;
    webkit_uri_request_get_uri(Ptr) -> Text;
    webkit_user_content_manager_add_script(Ptr, Ptr);
    webkit_user_script_new(Text, c_int, c_int, Ptr, Ptr) -> Ptr;
    webkit_user_script_unref(Ptr);
    webkit_web_context_add_path_to_sandbox(Ptr, Text, Bool);
    webkit_web_context_get_cookie_manager(Ptr) -> Ptr;
    webkit_web_context_new_with_website_data_manager(Ptr) -> Ptr;
    webkit_web_context_set_cache_model(Ptr, c_int);
    webkit_web_context_set_sandbox_enabled(Ptr, Bool);
    webkit_web_view_execute_editing_command_with_argument(Ptr, Text, Text);
    webkit_web_view_get_is_web_process_responsive(Ptr) -> Bool;
    webkit_web_view_get_settings(Ptr) -> Ptr;
    webkit_web_view_get_type() -> usize;
    webkit_web_view_get_user_content_manager(Ptr) -> Ptr;
    webkit_web_view_load_uri(Ptr, Text);
    webkit_web_view_reload(Ptr);
    webkit_web_view_reload_bypass_cache(Ptr);
    webkit_web_view_set_background_color(Ptr, *const [f64; 4]);
    webkit_web_view_set_is_muted(Ptr, Bool);
    webkit_web_view_set_zoom_level(Ptr, f64);
    webkit_web_view_terminate_web_process(Ptr);
    webkit_website_data_manager_new(Text, ...) -> Ptr;
    webkit_website_policies_new_with_policies(Text, ...) -> Ptr;
}

#[repr(C)]
struct List {
    data: Ptr,
    next: *mut Self,
    before: *mut Self,
}

/// An error, as GTK tells it.
#[repr(C)]
struct Wrong {
    kind: u32,
    code: c_int,
    text: Text,
}

/// What all events of GDK begin with.
#[repr(C)]
struct Event {
    kind: c_int,
    window: Ptr,
    sent: i8,
    time: u32,
}

#[repr(C)]
struct Pointed {
    event: Event,
    at: [f64; 2],
    axes: Ptr,
    held: u32,
    /// Not for a move.
    button: u32,
    device: Ptr,
    on_screen: [f64; 2],
}

#[repr(C)]
struct Scrolled {
    event: Event,
    at: [f64; 2],
    held: u32,
    direction: c_int,
    device: Ptr,
    on_screen: [f64; 2],
    far: [f64; 2],
    ends: u32,
}

#[repr(C)]
struct Pressed {
    event: Event,
    held: u32,
    key: u32,
    length: c_int,
    text: Text,
    code: u16,
    group: u8,
    is_modifier: u32,
}

#[repr(C)]
struct Focused {
    kind: c_int,
    window: Ptr,
    sent: i8,
    is: i16,
}

const MOVED: c_int = 3;
const PRESSED: c_int = 4;
const RELEASED: c_int = 7;
const KEY_DOWN: c_int = 8;
const KEY_UP: c_int = 9;
const FOCUS: c_int = 12;
const SCROLLED: c_int = 31;
/// A picture may come so much early: the clocks of the page and of the pictures are not the same.
const EARLY: Duration = Duration::from_millis(3);

static LIBRARY: OnceLock<Library> = OnceLock::new();

fn lib() -> &'static Library {
    LIBRARY.get().expect("it is loaded first")
}

fn string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

unsafe fn text(from: Text) -> String {
    if from.is_null() { String::new() } else { unsafe { CStr::from_ptr(from) }.to_string_lossy().into_owned() }
}

/// All that this process has. GTK is for one thread.
struct Helper {
    socket: UnixStream,
    asks: Receiver<Ask>,
    data: Ptr,
    /// For pages of the web. Those of files have others, as each may read other files.
    web: Ptr,
    cookies: Ptr,
    sandbox: bool,
    /// A window that nobody sees, for the pages that are pictures: only what is in a window plays films.
    hidden: u32,
    /// How much larger pages in windows are, as the user has set their display.
    zoom: f64,
    /// Cookies have changed, and are told of soon.
    changed: Cell<bool>,
    views: RefCell<HashMap<u64, Rc<View>>>,
}

thread_local!(static HELPER: OnceCell<Helper> = const { OnceCell::new() });

/// Whoever calls from outside may do so before it is there, or after a page was closed.
fn with<T: Default>(work: impl FnOnce(&Helper) -> T) -> T {
    HELPER.with(|helper| helper.get().map(work)).unwrap_or_default()
}

fn view(number: usize) -> Option<Rc<View>> {
    with(|helper| helper.views.borrow().get(&(number as u64)).cloned())
}

fn tell(what: &Tell) {
    say(&with(|helper| helper.socket.try_clone().ok()), what);
}

fn say(socket: &Option<UnixStream>, what: &Tell) {
    let mut line = serde_json::to_vec(what).unwrap_or_default();
    line.push(b'\n');
    _ = socket.as_ref().map(|mut socket| socket.write_all(&line));
}

/// Is the engine for the Umbercast that began this process, and ends with it. Returns if there is none.
pub fn help() {
    let socket = unsafe { UnixStream::from_raw_fd(0) };
    let (Ok(asks), answers) = (socket.try_clone(), socket.try_clone().ok()) else { return };
    let mut asks = BufReader::new(asks).lines().map_while(Result::ok);
    let Some(begin) = asks.next().and_then(|line| serde_json::from_str::<Begin>(&line).ok()) else { return };
    // No copy of the memory if this or a page crashes: that is what the 1 means to Linux. Addresses and log-ins are in it.
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 1, rlim_max: 1 });
        // For whoever looks at what runs: it would be called "exe".
        libc::prctl(libc::PR_SET_NAME, c"umbercast-pages".as_ptr());
    }
    let (order, ordered) = channel();
    if let Err(why) = start(socket, ordered, &begin) {
        return say(&answers, &Tell::None(why));
    }
    thread::spawn(move || {
        for ask in asks.filter_map(|line| serde_json::from_str(&line).ok()) {
            _ = order.send(ask);
            unsafe { (lib().g_idle_add_full)(0, on_asked, 0, null_mut()) };
        }
        unsafe { libc::_exit(0) };
    });
    unsafe { (lib().gtk_main)() };
}

fn start(socket: UnixStream, asks: Receiver<Ask>, begin: &Begin) -> Result<(), String> {
    let all = unsafe { libc::dlopen(c"libwebkit2gtk-4.1.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
    if all.is_null() {
        return Err("Web pages need WebKitGTK, which is missing. Install the package \"libwebkit2gtk-4.1-0\" of your system (\"webkit2gtk4.1\" on Fedora, \"webkit2gtk-4.1\" on Arch).".into());
    }
    let lib = unsafe { Library::of(all) }.ok_or("The WebKitGTK of your system is too old for web pages. Umbercast needs version 2.42 or a newer one.")?;
    let lib = LIBRARY.get_or_init(|| lib);
    unsafe {
        // What the sound settings of the desktop call it.
        (lib.g_set_prgname)(c"Umbercast".as_ptr());
        if (lib.gtk_init_check)(null_mut(), null_mut()) == 0 {
            return Err("There is no display for web pages.".into());
        }
        let (settings, mut dpi) = ((lib.gtk_settings_get_default)(), 0 as c_int);
        (lib.g_object_get)(settings, c"gtk-xft-dpi".as_ptr(), &raw mut dpi, null::<c_char>());
        (lib.g_object_set)(settings, c"gtk-xft-dpi".as_ptr(), 96 * 1024 as c_int, null::<c_char>());
        let hidden = desk::x().and_then(|x| {
            let one = x.to.generate_id().ok()?;
            x.to.create_window(0, one, x.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).ok()?.check().ok()?;
            Some(one)
        });
        let hidden = hidden.ok_or("There is no display for web pages.")?;
        let folder = string(&begin.folder.to_string_lossy());
        let data = (lib.webkit_website_data_manager_new)(c"base-data-directory".as_ptr(), folder.as_ptr(), c"base-cache-directory".as_ptr(), folder.as_ptr(), null::<c_char>());
        let sandbox = has_sandbox();
        let web = context(data, sandbox, None);
        let cookies = (lib.webkit_web_context_get_cookie_manager)(web);
        if !begin.cookies.is_empty() {
            put(cookies, &begin.cookies);
        }
        connect(cookies, c"changed", on_cookies as _, 0);
        let zoom = if dpi > 0 { (f64::from(dpi) / 1024.0 / 96.0).clamp(0.5, 4.0) } else { 1.0 };
        HELPER.with(|helper| _ = helper.set(Helper { socket, asks, data, web, cookies, sandbox, hidden, zoom, changed: Cell::new(false), views: RefCell::default() }));
    }
    Ok(())
}

/// Whether the system lets the engine lock up what runs the scripts of pages. The engine ends if it is told to and cannot.
fn has_sandbox() -> bool {
    let runs = |program: &str, arguments: &[&str]| Command::new(program).args(arguments).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    runs("bwrap", &["--unshare-user", "--unshare-pid", "--ro-bind", "/", "/", "true"]) && runs("xdg-dbus-proxy", &["--version"])
}

/// What pages have in common. `file`: for one that is a file of the user's.
unsafe fn context(data: Ptr, sandbox: bool, file: Option<&Path>) -> Ptr {
    let lib = lib();
    unsafe {
        let context = (lib.webkit_web_context_new_with_website_data_manager)(data);
        // Keeps next to nothing: whoever has the address of an alert can use it.
        (lib.webkit_web_context_set_cache_model)(context, 0);
        if let Some(folder) = file.and_then(readable).filter(|_| sandbox) {
            (lib.webkit_web_context_add_path_to_sandbox)(context, string(&folder.to_string_lossy()).as_ptr(), 1);
        }
        (lib.webkit_web_context_set_sandbox_enabled)(context, sandbox.into());
        connect(context, c"download-started", on_download as _, 0);
        context
    }
}

/// What a page that is a file can read: its folder, and the one that this is in, as overlays have their films there. Not all
/// that the user has.
fn readable(file: &Path) -> Option<&Path> {
    std::env::var_os("HOME").map_or(Some(file), |home| beside(file, Path::new(&home)))
}

fn beside<'a>(file: &'a Path, home: &Path) -> Option<&'a Path> {
    // On some systems there are two ways to it.
    let real = |at: &Path| at.canonicalize().unwrap_or_else(|_| at.to_owned());
    let (folder, home) = (file.parent()?, real(home));
    [folder.parent(), Some(folder), Some(file)].into_iter().flatten().find(|at| !home.starts_with(real(at)))
}

unsafe fn connect(to: Ptr, what: &CStr, call: *const (), number: usize) {
    unsafe { (lib().g_signal_connect_data)(to, what.as_ptr(), call as Ptr, number, null_mut(), 0) };
}

/// Gives the engine the cookies it had, before any page is opened.
unsafe fn put(manager: Ptr, cookies: &[Cookie]) {
    extern "C" fn done(_: Ptr, _: Ptr, done: usize) {
        unsafe { (*(done as *const Cell<bool>)).set(true) };
    }
    extern "C" fn late(_: usize) -> Bool {
        0
    }
    let (lib, mut list) = (lib(), null_mut());
    unsafe {
        for one in cookies {
            let [name, value, domain, path] = [&one.name, &one.value, &one.domain, &one.path].map(|t| string(t));
            let cookie = (lib.soup_cookie_new)(name.as_ptr(), value.as_ptr(), domain.as_ptr(), path.as_ptr(), -1);
            let until = (lib.g_date_time_new_from_unix_utc)(one.expires);
            if !until.is_null() {
                (lib.soup_cookie_set_expires)(cookie, until);
                (lib.g_date_time_unref)(until);
            }
            (lib.soup_cookie_set_secure)(cookie, one.secure.into());
            (lib.soup_cookie_set_http_only)(cookie, one.http_only.into());
            (lib.soup_cookie_set_same_site_policy)(cookie, one.same_site);
            list = (lib.g_list_append)(list, cookie);
        }
        // Kept for ever, as it could still be told of it after we stopped waiting.
        let is_done: &'static Cell<bool> = Box::leak(Box::default());
        (lib.webkit_cookie_manager_replace_cookies)(manager, list, null_mut(), done, is_done as *const _ as usize);
        let (until, wait) = (Instant::now() + Duration::from_secs(5), 5000);
        (lib.g_timeout_add)(wait, late, 0);
        while !is_done.get() && Instant::now() < until {
            (lib.g_main_context_iteration)(null_mut(), 1);
        }
        free(list, lib.soup_cookie_free);
    }
}

unsafe fn free(list: *mut List, each: unsafe extern "C" fn(Ptr)) {
    unsafe {
        items(list).into_iter().for_each(|one| each(one));
        (lib().g_list_free)(list);
    }
}

unsafe fn items(list: *mut List) -> Vec<Ptr> {
    std::iter::successors(unsafe { list.as_ref() }, |one| unsafe { one.next.as_ref() }).map(|one| one.data).collect()
}

extern "C" fn on_cookies(_: Ptr, _: usize) {
    with(|helper| {
        if !helper.changed.replace(true) {
            unsafe { (lib().g_timeout_add)(1000, on_cookies_rest, 0) };
        }
    });
}

extern "C" fn on_cookies_rest(_: usize) -> Bool {
    with(|helper| {
        helper.changed.set(false);
        unsafe { (lib().webkit_cookie_manager_get_all_cookies)(helper.cookies, null_mut(), on_all_cookies, 0) };
    });
    0
}

extern "C" fn on_all_cookies(manager: Ptr, result: Ptr, _: usize) {
    let lib = lib();
    unsafe {
        let list = (lib.webkit_cookie_manager_get_all_cookies_finish)(manager, result, null_mut());
        let one = |cookie: Ptr| {
            // Without an end it is for this time only.
            let until = (lib.soup_cookie_get_expires)(cookie);
            (!until.is_null()).then(|| Cookie {
                name: text((lib.soup_cookie_get_name)(cookie)),
                value: text((lib.soup_cookie_get_value)(cookie)),
                domain: text((lib.soup_cookie_get_domain)(cookie)),
                path: text((lib.soup_cookie_get_path)(cookie)),
                expires: (lib.g_date_time_to_unix)(until),
                secure: (lib.soup_cookie_get_secure)(cookie) != 0,
                http_only: (lib.soup_cookie_get_http_only)(cookie) != 0,
                same_site: (lib.soup_cookie_get_same_site_policy)(cookie),
            })
        };
        let all = items(list).into_iter().filter_map(one).collect();
        free(list, lib.soup_cookie_free);
        tell(&Tell::Cookies(all));
    }
}

extern "C" fn on_asked(_: usize) -> Bool {
    while let Some(ask) = with(|helper| helper.asks.try_recv().ok()) {
        obey(ask);
    }
    0
}

fn obey(ask: Ask) {
    let of = |number: u64| view(number as usize);
    match ask {
        Ask::Open(number, site) => {
            let view = with(|helper| unsafe { View::open(helper, number, &site) }.map(Rc::new));
            let Some(view) = view else { return tell(&Tell::Failed(number, "The page could not be opened.".into())) };
            with(|helper| _ = helper.views.borrow_mut().insert(number, view.clone()));
            view.begin(&site);
        }
        Ask::Close(number) => _ = with(|helper| helper.views.borrow_mut().remove(&number)),
        Ask::Seen(number, seen) => of(number).into_iter().for_each(|view| view.is_seen(seen)),
        Ask::Place(number, place) => {
            let Some(view) = of(number) else { return };
            view.place.replace(place);
            view.put();
        }
        Ask::Reload(number, all) => of(number).into_iter().for_each(|view| unsafe { if all { (lib().webkit_web_view_reload_bypass_cache)(view.web) } else { (lib().webkit_web_view_reload)(view.web) } }),
        Ask::Touch(number, touch) => of(number).into_iter().for_each(|view| view.touch(&touch)),
        Ask::Taken(number) => of(number).into_iter().for_each(|view| {
            view.taken.set(true);
            view.paint();
        }),
        Ask::Crash(number) => of(number).into_iter().for_each(|view| unsafe { (lib().webkit_web_view_terminate_web_process)(view.web) }),
    }
}

/// Where the pictures of a page go: memory that Umbercast reads as a file.
struct Easel {
    file: c_int,
    memory: Ptr,
    long: usize,
    surface: Ptr,
    brush: Ptr,
}

impl Drop for Easel {
    fn drop(&mut self) {
        unsafe {
            (lib().cairo_destroy)(self.brush);
            (lib().cairo_surface_destroy)(self.surface);
            libc::munmap(self.memory, self.long);
            libc::close(self.file);
        }
    }
}

impl Easel {
    fn new((wide, high): (u32, u32)) -> Option<Self> {
        let (lib, long) = (lib(), wide as usize * high as usize * 4);
        unsafe {
            let file = libc::memfd_create(c"umbercast-page".as_ptr(), libc::MFD_CLOEXEC);
            if file < 0 || libc::ftruncate(file, long as i64) < 0 {
                return None;
            }
            let memory = libc::mmap(null_mut(), long, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file, 0);
            if memory == libc::MAP_FAILED {
                return None;
            }
            let surface = (lib.cairo_image_surface_create_for_data)(memory.cast(), 0, wide as c_int, high as c_int, wide as c_int * 4);
            Some(Self { file, memory, long, surface, brush: (lib.cairo_create)(surface) })
        }
    }
}

struct View {
    number: u64,
    web: Ptr,
    window: Ptr,
    context: Ptr,
    /// Nothing for one in a window.
    easel: Option<Easel>,
    /// The window it is in, as the X server knows it.
    own: u32,
    size: (u32, u32),
    is_file: bool,
    every: Duration,
    /// When the next picture is due, and what waits for that.
    due: Cell<Instant>,
    timer: Cell<u32>,
    /// It looks different than the last picture.
    dirty: Cell<bool>,
    /// The last picture was taken.
    taken: Cell<bool>,
    painting: Cell<bool>,
    /// Which buttons are held.
    held: Cell<u32>,
    focused: Cell<bool>,
    place: RefCell<Place>,
    there: Cell<bool>,
}

impl Drop for View {
    fn drop(&mut self) {
        let lib = lib();
        unsafe {
            if self.timer.get() != 0 {
                (lib.g_source_remove)(self.timer.get());
            }
            (lib.gtk_widget_destroy)(self.window);
            (lib.g_object_unref)(self.context);
        }
    }
}

impl View {
    unsafe fn open(helper: &Helper, number: u64, site: &Opening) -> Option<Self> {
        let lib = lib();
        let easel = if site.window.is_none() { Some(Easel::new(site.size)?) } else { None };
        unsafe {
            let context = match &site.file {
                Some(file) => context(helper.data, helper.sandbox, Some(file)),
                None => (lib.g_object_ref)(helper.web),
            };
            // The sound of an alert waits for no click.
            let policies = (lib.webkit_website_policies_new_with_policies)(c"autoplay".as_ptr(), 0 as c_int, null::<c_char>());
            let web = (lib.g_object_new)((lib.webkit_web_view_get_type)(), c"web-context".as_ptr(), context, c"website-policies".as_ptr(), policies, null::<c_char>());
            (lib.g_object_unref)(policies);
            // One that the desktop leaves alone.
            let window = (lib.gtk_window_new)(1);
            if easel.is_some() {
                (lib.gtk_widget_set_size_request)(web, site.size.0 as c_int, site.size.1 as c_int);
                (lib.webkit_web_view_set_background_color)(web, &[0.0; 4]);
            } else {
                (lib.webkit_web_view_set_zoom_level)(web, helper.zoom);
            }
            (lib.gtk_container_add)(window, web);
            (lib.gtk_widget_show)(web);
            (lib.gtk_widget_realize)(window);
            let inner = (lib.gtk_widget_get_window)(window);
            // Otherwise it waits after each picture for a desktop that does not know of it.
            (lib.gdk_x11_window_set_frame_sync_enabled)(inner, 0);
            let own = (lib.gdk_x11_window_get_xid)(inner) as u32;
            // The next order comes from somebody else, as far as the X server knows.
            (lib.gdk_display_sync)((lib.gdk_display_get_default)());
            let x = desk::x()?;
            _ = x.to.xfixes_query_version(5, 0).ok()?.reply();
            x.to.reparent_window(own, site.window.unwrap_or(helper.hidden), 0, 0).ok()?.check().ok()?;
            let every = Duration::from_secs(1) / site.fps.max(1);
            Some(Self { number, web, window, context, easel, own, size: site.size, is_file: site.file.is_some(), every, due: Cell::new(Instant::now()), timer: Cell::default(), dirty: Cell::default(), taken: Cell::new(true), painting: Cell::default(), held: Cell::default(), focused: Cell::default(), place: RefCell::default(), there: Cell::default() })
        }
    }

    /// Keeps it to showing and playing, and opens the page. One in a window may also ask the user things, and its links open
    /// in the user's own browser.
    fn begin(&self, site: &Opening) {
        let (lib, web, dock) = (lib(), self.web, self.easel.is_none());
        let on = |what: &CStr, call: *const ()| unsafe { connect(web, what, call, self.number as usize) };
        on(c"load-changed", on_load as _);
        on(c"load-failed", on_failed as _);
        on(c"load-failed-with-tls-errors", on_not_secure as _);
        on(c"web-process-terminated", on_crash as _);
        on(c"notify::is-web-process-responsive", on_silence as _);
        on(c"decide-policy", on_policy as _);
        on(c"create", on_window as _);
        on(c"permission-request", on_permission as _);
        on(c"authenticate", on_password as _);
        on(c"print", on_nothing as _);
        if dock {
            on(c"button-press-event", on_press as _);
        } else {
            on(c"draw", on_draw as _);
            on(c"script-dialog", on_dialog as _);
            on(c"context-menu", on_menu as _);
            on(c"show-option-menu", on_choice as _);
            on(c"run-file-chooser", on_file as _);
        }
        unsafe {
            let settings = (lib.webkit_web_view_get_settings)(web);
            // Cameras are there for pages to ask for, and then they do not get them. Without, some stop in the middle.
            (lib.g_object_set)(settings, c"enable-media-stream".as_ptr(), 1 as c_int, c"enable-fullscreen".as_ptr(), 0 as c_int, null::<c_char>());
            (lib.webkit_web_view_set_is_muted)(web, site.mute.into());
            if !site.css.trim().is_empty() {
                let script = (lib.webkit_user_script_new)(string(&dressed(&site.css)).as_ptr(), 1, 0, null_mut(), null_mut());
                (lib.webkit_user_content_manager_add_script)((lib.webkit_web_view_get_user_content_manager)(web), script);
                (lib.webkit_user_script_unref)(script);
            }
            (lib.webkit_web_view_load_uri)(web, string(&site.address).as_ptr());
        }
        if let Some(easel) = &self.easel {
            tell(&Tell::Room(self.number, easel.file));
            self.is_seen(site.seen);
        }
    }

    fn is_seen(&self, seen: bool) {
        if self.easel.is_some() {
            unsafe { if seen { (lib().gtk_widget_show)(self.window) } else { (lib().gtk_widget_hide)(self.window) } };
        }
    }

    /// Puts its window where it belongs. It is seen only while there is something in it.
    fn put(&self) {
        let ([left, top, wide, high], over) = { let place = self.place.borrow(); (place.at, place.over.clone()) };
        let Some(x) = desk::x().filter(|_| self.easel.is_none()) else { return };
        unsafe {
            if !(self.there.get() && wide > 0 && high > 0) {
                return (lib().gtk_widget_hide)(self.window);
            }
            (lib().gtk_window_move)(self.window, left, top);
            (lib().gtk_window_resize)(self.window, wide, high);
        }
        let part = |[a, b, w, h]: [i32; 4]| Rectangle { x: a as i16, y: b as i16, width: w.max(0) as u16, height: h.max(0) as u16 };
        let holes: Vec<Rectangle> = over.iter().map(|[a, b, w, h]| part([a - left, b - top, *w, *h])).collect();
        let shape = || -> Result<(), x11rb::errors::ReplyOrIdError> {
            let (whole, hole) = (x.to.generate_id()?, x.to.generate_id()?);
            x.to.xfixes_create_region(whole, &[part([0, 0, wide, high])])?;
            x.to.xfixes_create_region(hole, &holes)?;
            x.to.xfixes_subtract_region(whole, hole, whole)?;
            x.to.xfixes_set_window_shape_region(self.own, SK::BOUNDING, 0, 0, whole)?;
            x.to.xfixes_destroy_region(whole)?;
            x.to.xfixes_destroy_region(hole)?;
            Ok(x.to.flush()?)
        };
        _ = shape();
        unsafe { (lib().gtk_widget_show)(self.window) };
    }

    /// Paints a new picture, if there is one to paint, the last one was taken, and it is time.
    fn paint(&self) {
        let Some(easel) = self.easel.as_ref().filter(|_| self.dirty.get() && self.taken.get() && self.timer.get() == 0) else { return };
        let (lib, now) = (lib(), Instant::now());
        // Hidden, it would be empty. It is drawn anew when it is shown again.
        if unsafe { (lib.gtk_widget_get_mapped)(self.web) } == 0 {
            return;
        }
        let left = self.due.get().saturating_duration_since(now);
        if left > EARLY {
            return self.timer.set(unsafe { (lib.g_timeout_add)(left.as_millis() as u32, on_time, self.number as usize) });
        }
        // One that is late does not catch up.
        self.due.set((self.due.get() + self.every).max(now));
        self.dirty.set(false);
        self.taken.set(false);
        self.painting.set(true);
        unsafe {
            (lib.cairo_save)(easel.brush);
            // Nothing stays of the one before.
            (lib.cairo_set_operator)(easel.brush, 0);
            (lib.cairo_paint)(easel.brush);
            (lib.cairo_restore)(easel.brush);
            (lib.gtk_widget_draw)(self.web, easel.brush);
            (lib.cairo_surface_flush)(easel.surface);
        }
        self.painting.set(false);
        tell(&Tell::Picture(self.number));
    }

    /// Hands it an event as if it came from the user, who has it only as a picture.
    unsafe fn send<T>(&self, kind: c_int, keys: bool, fill: impl FnOnce(&mut T, Ptr, u32)) {
        let lib = lib();
        unsafe {
            let (event, seat) = ((lib.gdk_event_new)(kind), (lib.gdk_display_get_default_seat)((lib.gdk_display_get_default)()));
            let device = if keys { (lib.gdk_seat_get_keyboard)(seat) } else { (lib.gdk_seat_get_pointer)(seat) };
            // Both are let go of with the event.
            let window = (lib.g_object_ref)((lib.gtk_widget_get_window)(self.web));
            static BEGUN: OnceLock<Instant> = OnceLock::new();
            fill(&mut *event.cast::<T>(), window, BEGUN.get_or_init(Instant::now).elapsed().as_millis() as u32 + 1);
            if kind == FOCUS { (lib.gtk_widget_send_focus_change)(self.web, event) } else {
                (lib.gdk_event_set_device)(event, device);
                (lib.gtk_widget_event)(self.web, event)
            };
            (lib.gdk_event_free)(event);
        }
    }

    fn focus(&self) {
        if !self.focused.replace(true) {
            unsafe {
                (lib().gtk_widget_grab_focus)(self.web);
                self.send(FOCUS, true, |to: &mut Focused, window, _| *to = Focused { kind: FOCUS, window, sent: 1, is: 1 });
            }
        }
    }

    fn touch(&self, touch: &Touch) {
        // It has no window before it was shown for the first time.
        if self.easel.is_none() || unsafe { (lib().gtk_widget_get_window)(self.web) }.is_null() {
            return;
        }
        let point = |kind: c_int, x: f32, y: f32, button: u32| {
            let at = [f64::from(x), f64::from(y)];
            unsafe { self.send(kind, false, |to: &mut Pointed, window, time| *to = Pointed { event: Event { kind, window, sent: 1, time }, at, axes: null_mut(), held: self.held.get(), button, device: null_mut(), on_screen: at }) };
        };
        let bit = |button: u8| 0x100 << u32::from(button).min(2);
        match touch {
            Touch::Move(x, y) => point(MOVED, *x, *y, 0),
            // The engine itself counts how often it was clicked.
            Touch::Press(.., 2..) | Touch::Release(.., 2..) => {}
            Touch::Press(x, y, button, _) => {
                self.focus();
                point(PRESSED, *x, *y, u32::from(*button) + 1);
                self.held.set(self.held.get() | bit(*button));
            }
            Touch::Release(x, y, button, _) => {
                point(RELEASED, *x, *y, u32::from(*button) + 1);
                self.held.set(self.held.get() & !bit(*button));
            }
            Touch::Wheel(x, y, right, down) => {
                let (at, far) = ([f64::from(*x), f64::from(*y)], [step(self.size.0, *right), step(self.size.1, *down)]);
                unsafe { self.send(SCROLLED, false, |to: &mut Scrolled, window, time| *to = Scrolled { event: Event { kind: SCROLLED, window, sent: 1, time }, at, held: self.held.get(), direction: 4, device: null_mut(), on_screen: at, far, ends: 0 }) };
            }
            Touch::Write(text) => {
                self.focus();
                unsafe { (lib().webkit_web_view_execute_editing_command_with_argument)(self.web, c"InsertText".as_ptr(), string(text).as_ptr()) };
            }
            Touch::Key { key, down, shift, ctrl, alt, .. } => {
                let Some((name, code)) = key_of(*key) else { return };
                let (kind, held) = (if *down { KEY_DOWN } else { KEY_UP }, u32::from(*shift) | u32::from(*ctrl) << 2 | u32::from(*alt) << 3);
                self.focus();
                unsafe { self.send(kind, true, |to: &mut Pressed, window, time| *to = Pressed { event: Event { kind, window, sent: 1, time }, held, key: name, length: 0, text: null(), code, group: 0, is_modifier: 0 }) };
            }
        }
    }
}

/// How many steps of a wheel so many pixels are: the engine takes larger ones in a larger page.
fn step(side: u32, pixels: f32) -> f64 {
    f64::from(pixels) / f64::from(side).powf(2.0 / 3.0).floor()
}

/// The name that X has for a key, and its place on the keyboard, from the number that Windows gives it.
fn key_of(key: u16) -> Option<(u32, u16)> {
    Some(match key {
        0x08 => (0xFF08, 22),
        0x09 => (0xFF09, 23),
        0x0D => (0xFF0D, 36),
        0x21 => (0xFF55, 112),
        0x22 => (0xFF56, 117),
        0x23 => (0xFF57, 115),
        0x24 => (0xFF50, 110),
        0x25 => (0xFF51, 113),
        0x26 => (0xFF52, 111),
        0x27 => (0xFF53, 114),
        0x28 => (0xFF54, 116),
        0x2E => (0xFFFF, 119),
        0x41 => (0x61, 38),
        0x59 => (0x79, 29),
        0x5A => (0x7A, 52),
        _ => return None,
    })
}

extern "C" fn on_time(number: usize) -> Bool {
    if let Some(view) = view(number) {
        view.timer.set(0);
        view.paint();
    }
    0
}

/// Something of the page has changed. It is painted when it is time, and not here.
extern "C" fn on_draw(_: Ptr, _: Ptr, number: usize) -> Bool {
    let Some(view) = view(number).filter(|view| !view.painting.get()) else { return 0 };
    view.dirty.set(true);
    view.paint();
    1
}

extern "C" fn on_load(_: Ptr, what: c_int, number: usize) {
    // It is this page now, and not the one before.
    if let (2, Some(view)) = (what, view(number)) {
        view.there.set(true);
        tell(&Tell::Loaded(view.number));
        view.put();
    }
}

fn fails(number: usize, why: &str) -> Bool {
    if let Some(view) = view(number) {
        view.there.set(false);
        view.put();
        tell(&Tell::Failed(view.number, why.into()));
    }
    1
}

extern "C" fn on_failed(_: Ptr, _: c_int, _: Text, why: *const Wrong, number: usize) -> Bool {
    let (kind, code) = unsafe { ((*why).kind, (*why).code) };
    // It gave way to another, or may not go there.
    let (policy, network) = unsafe { ((lib().webkit_policy_error_quark)(), (lib().webkit_network_error_quark)()) };
    if kind == policy || kind == network && code == 302 { 1 } else { fails(number, "The page cannot be reached.") }
}

extern "C" fn on_not_secure(_: Ptr, _: Text, _: Ptr, _: u32, number: usize) -> Bool {
    fails(number, "The page cannot prove whose it is, so it was not opened.")
}

fn crashes(number: usize) {
    if let Some(view) = view(number) {
        view.there.set(false);
        view.put();
        tell(&Tell::Crashed(view.number));
    }
}

extern "C" fn on_crash(_: Ptr, _: c_int, number: usize) {
    crashes(number);
}

/// The engine says this after 3 seconds, which a page can need on a computer that has much to do.
extern "C" fn on_silence(web: Ptr, _: Ptr, number: usize) {
    if is_silent(web) {
        unsafe { (lib().g_timeout_add)(12_000, on_long_silence, number) };
    }
}

extern "C" fn on_long_silence(number: usize) -> Bool {
    if view(number).is_some_and(|view| is_silent(view.web)) {
        crashes(number);
    }
    0
}

fn is_silent(web: Ptr) -> bool {
    unsafe { (lib().webkit_web_view_get_is_web_process_responsive)(web) == 0 }
}

unsafe fn goes_to(action: Ptr) -> String {
    unsafe { text((lib().webkit_uri_request_get_uri)((lib().webkit_navigation_action_get_request)(action))) }
}

/// A link that wants a window of its own: the user's browser opens it, if they clicked on it in a dock.
unsafe fn link(view: &View, action: Ptr) {
    unsafe {
        if view.easel.is_none() && (lib().webkit_navigation_action_is_user_gesture)(action) != 0 {
            tell(&Tell::Link(goes_to(action)));
        }
    }
}

extern "C" fn on_policy(_: Ptr, decision: Ptr, kind: c_int, number: usize) -> Bool {
    let (lib, Some(view)) = (lib(), view(number)) else { return 0 };
    let good = unsafe {
        match kind {
            0 => may_go(&goes_to((lib.webkit_navigation_policy_decision_get_navigation_action)(decision)), view.is_file),
            1 => {
                link(&view, (lib.webkit_navigation_policy_decision_get_navigation_action)(decision));
                false
            }
            // What it cannot show, it would save.
            _ => (lib.webkit_response_policy_decision_is_mime_type_supported)(decision) != 0,
        }
    };
    if !good {
        unsafe { (lib.webkit_policy_decision_ignore)(decision) };
    }
    (!good).into()
}

extern "C" fn on_window(_: Ptr, action: Ptr, number: usize) -> Ptr {
    view(number).into_iter().for_each(|view| unsafe { link(&view, action) });
    null_mut()
}

extern "C" fn on_permission(_: Ptr, request: Ptr, _: usize) -> Bool {
    unsafe { (lib().webkit_permission_request_deny)(request) };
    1
}

extern "C" fn on_password(_: Ptr, request: Ptr, _: usize) -> Bool {
    unsafe { (lib().webkit_authentication_request_cancel)(request) };
    1
}

extern "C" fn on_download(_: Ptr, download: Ptr, _: usize) {
    unsafe { (lib().webkit_download_cancel)(download) };
}

extern "C" fn on_nothing(_: Ptr, _: Ptr, _: usize) -> Bool {
    1
}

/// Nobody could answer. Only when a page asks whether it may be left, that is a yes.
extern "C" fn on_dialog(_: Ptr, dialog: Ptr, _: usize) -> Bool {
    if unsafe { (lib().webkit_script_dialog_get_dialog_type)(dialog) } == 3 {
        unsafe { (lib().webkit_script_dialog_confirm_set_confirmed)(dialog, 1) };
    }
    1
}

extern "C" fn on_menu(_: Ptr, _: Ptr, _: Ptr, _: Ptr, _: usize) -> Bool {
    1
}

/// Its list would open where the user has no picture of it.
extern "C" fn on_choice(_: Ptr, menu: Ptr, _: Ptr, _: Ptr, _: usize) -> Bool {
    unsafe { (lib().webkit_option_menu_close)(menu) };
    1
}

extern "C" fn on_file(_: Ptr, request: Ptr, _: usize) -> Bool {
    unsafe { (lib().webkit_file_chooser_request_cancel)(request) };
    1
}

/// Whoever clicks on it wants to write in it.
extern "C" fn on_press(_: Ptr, _: Ptr, number: usize) -> Bool {
    if let (Some(view), Some(x)) = (view(number), desk::x()) {
        _ = x.to.set_input_focus(InputFocus::PARENT, view.own, x11rb::CURRENT_TIME);
        _ = x.to.flush();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_of_a_file_never_reads_all_that_the_user_has() {
        let all = std::env::temp_dir().join(format!("umbercast-win-homes-{}", std::process::id()));
        std::fs::create_dir_all(all.join("real/me/pack/pages")).unwrap();
        std::os::unix::fs::symlink(all.join("real"), all.join("home")).unwrap();
        for home in ["home/me", "real/me"].map(|home| all.join(home)) {
            for (file, wanted) in [("real/me/pack/pages/a.html", "real/me/pack"), ("home/me/pack/a.html", "home/me/pack"), ("real/me/a.html", "real/me/a.html"), ("home/a.html", "home/a.html")] {
                assert_eq!(beside(&all.join(file), &home), Some(&*all.join(wanted)), "{file} with {home:?}");
            }
        }
        std::fs::remove_dir_all(all).unwrap();
    }
}
