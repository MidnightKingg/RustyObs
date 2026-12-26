//! What there is to capture: the displays and the windows, as the X server knows them. On Wayland that is the one for
//! older programs: it knows all displays, but only the windows of those programs. For the others, the desktop asks the user.

use std::fs::File;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::{env, fs};

use rusty_core::project::Size;
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, InputFocus, Window as Id};
use x11rb::rust_connection::RustConnection;

x11rb::atom_manager! {
    pub(crate) Names: NamesCookie {
        UTF8_STRING,
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST,
        _NET_CLIENT_LIST_STACKING,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
    }
}

/// The X server, and what it calls things.
pub(crate) struct X {
    pub to: RustConnection,
    pub root: Id,
    names: Names,
}

/// The one for the whole program. Nothing if there is none.
pub(crate) fn x() -> Option<&'static X> {
    static X: OnceLock<Option<X>> = OnceLock::new();
    X.get_or_init(|| {
        let (to, screen) = x11rb::connect(None).ok()?;
        let root = to.setup().roots.get(screen)?.root;
        // A newer way to ask is only answered to those who say that they know of it.
        _ = to.randr_query_version(1, 5).ok()?.reply();
        _ = to.res_query_version(1, 2).ok()?.reply();
        let names = Names::new(&to).ok()?.reply().ok()?;
        Some(X { to, root, names })
    })
    .as_ref()
}

impl X {
    /// The numbers that a window has under this name.
    fn numbers(&self, window: Id, name: Atom) -> Vec<u32> {
        let answer = self.to.get_property(false, window, name, AtomEnum::ANY, 0, 4096).ok().and_then(|a| a.reply().ok());
        answer.and_then(|a| Some(a.value32()?.collect())).unwrap_or_default()
    }

    fn title(&self, window: Id) -> String {
        let text = |name: Atom| self.to.get_property(false, window, name, AtomEnum::ANY, 0, 1024).ok()?.reply().ok().map(|a| a.value).filter(|t| !t.is_empty());
        text(self.names._NET_WM_NAME).map(|t| String::from_utf8_lossy(&t).into_owned()).or_else(|| text(AtomEnum::WM_NAME.into()).map(|t| t.into_iter().map(char::from).collect())).unwrap_or_default()
    }

    fn process(&self, window: Id) -> Option<u32> {
        // What the server itself knows is right also for a program in a box of its own, which has another number there.
        let known = || {
            let ask = ClientIdSpec { client: window, mask: ClientIdMask::LOCAL_CLIENT_PID };
            self.to.res_query_client_ids(&[ask]).ok()?.reply().ok()?.ids.first()?.value.first().copied()
        };
        known().or_else(|| self.numbers(window, self.names._NET_WM_PID).first().copied()).filter(|p| *p != 0)
    }

    fn front(&self) -> Option<Id> {
        self.numbers(self.root, self.names._NET_ACTIVE_WINDOW).first().copied().filter(|w| *w != 0)
    }

    /// Where a window is on the desktop: its left upper corner, and its size.
    pub fn place(&self, window: Id) -> Option<([i32; 2], Size)> {
        let shape = self.to.get_geometry(window).ok()?.reply().ok()?;
        let at = self.to.translate_coordinates(window, self.root, 0, 0).ok()?.reply().ok()?;
        Some(([at.dst_x.into(), at.dst_y.into()], (shape.width.into(), shape.height.into())))
    }

    fn window(&self, window: Id) -> Option<Window> {
        let kinds = self.numbers(window, self.names._NET_WM_WINDOW_TYPE);
        let hidden = self.numbers(window, self.names._NET_WM_STATE).contains(&self.names._NET_WM_STATE_SKIP_TASKBAR);
        let (title, process) = (self.title(window), self.process(window));
        if hidden || title.is_empty() || process == Some(std::process::id()) || kinds.iter().any(|k| [self.names._NET_WM_WINDOW_TYPE_DESKTOP, self.names._NET_WM_WINDOW_TYPE_DOCK].contains(k)) {
            return None;
        }
        Some(Window { handle: window as isize, program: process.and_then(program)?, title })
    }
}

/// Whether windows are Wayland's, and only the desktop itself can capture them.
pub(crate) fn on_wayland() -> bool {
    env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty())
}

/// `Ubuntu 24.04.3 LTS (ubuntu:GNOME, wayland)`
pub fn system() -> String {
    let about = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = about.lines().find_map(|line| line.strip_prefix("PRETTY_NAME=")).unwrap_or("Linux").trim_matches('"');
    let of = |name| env::var(name).unwrap_or_else(|_| "?".into());
    format!("{name} ({}, {})", of("XDG_CURRENT_DESKTOP"), of("XDG_SESSION_TYPE"))
}

#[derive(Clone, Debug)]
pub struct Display {
    pub handle: isize,
    /// `DP-1`
    pub device: String,
    pub label: String,
    pub size: Size,
    pub primary: bool,
}

/// The displays, the primary one first.
pub fn displays() -> Vec<Display> {
    let ask = |x: &X| Some(x.to.randr_get_monitors(x.root, true).ok()?.reply().ok()?.monitors);
    let mut all = Vec::new();
    for (monitor, n) in x().and_then(ask).unwrap_or_default().into_iter().zip(1..) {
        let name = x().and_then(|x| x.to.get_atom_name(monitor.name).ok()?.reply().ok()).map(|a| String::from_utf8_lossy(&a.name).into_owned()).unwrap_or_default();
        let size = (u32::from(monitor.width), u32::from(monitor.height));
        all.push(Display { handle: monitor.name as isize, label: format!("Display {n}: {name} ({}×{})", size.0, size.1), device: name, size, primary: monitor.primary });
    }
    all.sort_by_key(|d| !d.primary);
    // Some desktops call none of them so.
    all.first_mut().into_iter().for_each(|d| d.primary = true);
    all
}

/// Where on the desktop a display is.
pub(crate) fn display_place(handle: isize) -> Option<([i32; 2], Size)> {
    let monitors = x().and_then(|x| x.to.randr_get_monitors(x.root, true).ok()?.reply().ok())?.monitors;
    monitors.iter().find(|m| m.name as isize == handle).map(|m| ([m.x.into(), m.y.into()], (m.width.into(), m.height.into())))
}

/// The display that another program calls so, or the primary one for nothing.
pub fn display_called(name: &str) -> Option<String> {
    displays().into_iter().find(|d| name.is_empty() || d.device == name).map(|d| d.device)
}

/// How large a window is that is there now.
pub fn window_size(program: &str, title: &str) -> Option<Size> {
    let window = find_window(&windows(), program, title)?;
    x()?.place(u32::try_from(window).ok()?).map(|(_, size)| size)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub handle: isize,
    /// The file name of its program.
    pub program: String,
    pub title: String,
}

/// Stands for a window that the user chooses when the desktop asks. The X server gives nothing this number.
pub(crate) const ASKED: isize = 1;

/// The windows that are open, the topmost first. Not RustyObs' own.
pub fn windows() -> Vec<Window> {
    let list = |x: &X| {
        let all = [x.names._NET_CLIENT_LIST_STACKING, x.names._NET_CLIENT_LIST].iter().map(|name| x.numbers(x.root, *name)).find(|all| !all.is_empty());
        all.unwrap_or_default().into_iter().rev().filter_map(|w| x.window(w)).collect()
    };
    let mut all: Vec<Window> = x().map(list).unwrap_or_default();
    if on_wayland() {
        all.push(Window { handle: ASKED, program: "Wayland".into(), title: "The window you choose when your desktop asks".into() });
    }
    all
}

/// The title of the window that the user works with. Nothing if that is RustyObs, or if there is none.
pub fn in_front() -> Option<String> {
    let front = x()?.front()?;
    (x()?.process(front) != Some(std::process::id())).then(|| x().map(|x| x.title(front))).flatten()
}

/// The window that the user works with, unless it is one of RustyObs or of the desktop itself.
pub fn front_window() -> Option<isize> {
    x()?.window(x()?.front()?).map(|w| w.handle)
}

/// Gives a window of ours the keyboard back, which a page in it had.
pub fn take_keyboard(window: isize) {
    if let (Some(x), Ok(window)) = (x(), u32::try_from(window)) {
        _ = x.to.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME);
        _ = x.to.flush();
    }
}

/// The window that the user works with, if that is a game which fills its display.
pub fn game_in_front() -> Option<isize> {
    let front = x()?.front()?;
    let (at, size) = x()?.place(front)?;
    let fills = displays().iter().filter_map(|d| display_place(d.handle)).any(|(corner, display)| fills(at, size, corner, display));
    let whole = x()?.numbers(front, x()?.names._NET_WM_STATE).contains(&x()?.names._NET_WM_STATE_FULLSCREEN);
    if !fills || !whole {
        return None;
    }
    x()?.window(front).filter(|w| is_game(&w.program)).map(|w| w.handle)
}

fn fills(at: [i32; 2], size: Size, corner: [i32; 2], display: Size) -> bool {
    at[0] <= corner[0] && at[1] <= corner[1] && at[0] + size.0 as i32 >= corner[0] + display.0 as i32 && at[1] + size.1 as i32 >= corner[1] + display.1 as i32
}

/// Programs that also fill displays, and are no games. What is in them is nobody's business.
const NO_GAMES: [&str; 47] = [
    // Of the desktops.
    "gnome-shell", "plasmashell", "kwin_x11", "nautilus", "dolphin", "nemo", "thunar", "gnome-screenshot", "spectacle", "eog", "loupe", "gwenview", "evince", "okular", "remmina",
    // Browsers.
    "chrome", "chromium", "firefox", "firefox-bin", "opera", "brave", "vivaldi-bin", "zen", "librewolf", "epiphany",
    // Videos and music.
    "vlc", "mpv", "celluloid", "totem", "spotify", "plex",
    // Chats and calls.
    "discord", "slack", "teams-for-linux", "zoom", "telegram-desktop", "signal-desktop", "element-desktop",
    // Work.
    "soffice.bin", "code", "codium", "konsole", "kitty", "alacritty",
    // Shops for games, and programs that record.
    "steam", "steamwebhelper", "obs",
];

fn is_game(program: &str) -> bool {
    !NO_GAMES.contains(&program.to_lowercase().as_str())
}

/// The process of a window. Of a program that is several, the first, which began the others.
pub fn process_of(window: isize) -> Option<u32> {
    let mut found = x()?.process(u32::try_from(window).ok()?)?;
    let name = program(found);
    // Not for ever, whatever the system says.
    for _ in 0..16 {
        let Some(parent) = parent(found).filter(|p| program(*p) == name) else { break };
        found = parent;
    }
    Some(found)
}

/// The process that began this one.
pub(crate) fn parent(process: u32) -> Option<u32> {
    let about = fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
    // The name is in brackets, and can have any letters in it, also more brackets.
    about.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok().filter(|p| *p > 1)
}

/// The file name of the program of a process.
pub(crate) fn program(process: u32) -> Option<String> {
    let name = |path: &str| path.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).map(str::to_owned);
    let file = fs::read_link(format!("/proc/{process}/exe")).ok().and_then(|f| name(f.to_string_lossy().trim_end_matches(" (deleted)")));
    let begun = fs::read(format!("/proc/{process}/cmdline")).ok().and_then(|all| name(&String::from_utf8_lossy(all.split(|b| *b == 0).next()?)));
    match file {
        // Wine runs Windows' programs: which one is what counts.
        Some(file) if file.starts_with("wine") => begun.or(Some(file)),
        // Of another user, or guarded: its name is no secret all the same.
        None => begun.or_else(|| fs::read_to_string(format!("/proc/{process}/comm")).ok().map(|c| c.trim().to_owned())),
        file => file,
    }
}

/// The window of `program` with this title or, since titles change with what is open, any of its windows.
pub fn find_window(list: &[Window], program: &str, title: &str) -> Option<isize> {
    let mut same = list.iter().filter(|w| w.program.eq_ignore_ascii_case(program));
    same.clone().find(|w| w.title == title).or_else(|| same.next()).map(|w| w.handle)
}

pub fn window_is_there(handle: isize) -> bool {
    handle == ASKED || x().zip(u32::try_from(handle).ok()).is_some_and(|(x, w)| x.to.get_window_attributes(w).is_ok_and(|a| a.reply().is_ok()))
}

/// The desktop draws the title bars, in its own colours.
pub fn dress(_: isize, _: [u8; 3], _: [u8; 3], _: bool) {}

/// shortcut: no desktop leaves a window out of what is captured. Do it once there is a way.
pub fn hide_from_capture(_: isize, _: bool) {}

/// Puts a secret where the user can paste it from. Programs that keep what was copied are asked not to.
pub fn copy_secret(text: &str) {
    use arboard::SetExtLinux;
    // On Linux, a program itself hands out what was copied from it: for as long as this is there.
    static KEPT: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap();
    if kept.is_none() {
        *kept = arboard::Clipboard::new().ok();
    }
    _ = kept.as_mut().map(|c| c.set().exclude_from_history().text(text));
}

/// Whether this is the first RustyObs with this `name`; it is until it ends.
pub fn only_one(name: &str) -> bool {
    static KEPT: Mutex<Vec<File>> = Mutex::new(Vec::new());
    let folder = env::var_os("XDG_RUNTIME_DIR").map_or_else(env::temp_dir, PathBuf::from);
    // Where nothing can be written, there is no way to know.
    let Ok(file) = File::options().create(true).append(true).open(folder.join(name)) else { return true };
    let first = file.try_lock().is_ok();
    if first {
        KEPT.lock().unwrap().push(file);
    }
    first
}

/// How the window should begin, as another program asks for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Begin {
    InFront,
    /// Seen, but what the user types still goes where it went.
    Behind,
    Minimized,
}

pub fn begin() -> Begin {
    Begin::InFront
}

/// Brings the window with this title to the front.
pub fn bring_up(title: &str) {
    let Some(x) = x() else { return };
    let Some(window) = x.numbers(x.root, x.names._NET_CLIENT_LIST).into_iter().find(|w| x.title(*w) == title) else { return };
    // As a pager would, which is what the user is here: https://specifications.freedesktop.org/wm-spec
    let ask = ClientMessageEvent::new(32, window, x.names._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
    _ = x.to.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ask);
    _ = x.to.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_found_again_by_title_and_then_by_program() {
        let window = |handle, program: &str, title: &str| Window { handle, program: program.into(), title: title.into() };
        let list = [window(2, "game", "Lobby"), window(3, "game", "Level 1"), window(4, "other", "Level 1")];
        assert_eq!(find_window(&list, "Game", "Level 1"), Some(3));
        assert_eq!(find_window(&list, "game", "Level 9"), Some(2));
        assert_eq!(find_window(&list, "gone", "Level 1"), None);
    }

    #[test]
    fn a_game_fills_its_display_and_is_no_browser() {
        let second = ([2560, 0], (1920, 1080));
        assert!(fills([2560, 0], (1920, 1080), second.0, second.1) && fills([2559, -1], (1922, 1082), second.0, second.1));
        assert!(!fills([2560, 0], (1920, 1040), second.0, second.1) && !fills([2560, 30], (1920, 1080), second.0, second.1));
        assert!(is_game("Witcher3.exe") && !is_game("Discord") && !is_game("firefox"));
    }

    #[test]
    fn a_process_has_a_program_and_a_parent() {
        let own = std::process::id();
        assert_eq!(program(own), env::current_exe().unwrap().file_name().map(|n| n.to_string_lossy().into_owned()));
        assert_eq!(parent(own), Some(std::os::unix::process::parent_id()));
        assert_eq!((program(u32::MAX), parent(u32::MAX)), (None, None));
    }

    #[test]
    fn the_second_one_knows_that_it_is() {
        let name = format!("RustyObs-test-{}", std::process::id());
        assert!(only_one(&name) && !only_one(&name));
    }

    /// Of a display that only the tests have.
    #[test]
    #[ignore = "opens a window: run it on a display of its own"]
    fn displays_and_windows_are_found() {
        use std::process::Command;
        use std::time::{Duration, Instant};
        let displays = displays();
        assert!(displays[0].primary && displays[0].size.0 > 0 && displays[0].label.contains('×'), "{displays:?}");
        assert_eq!(display_place(displays[0].handle).unwrap().1, displays[0].size);
        let title = format!("A window of a test {}", std::process::id());
        let mut child = Command::new("xterm").args(["-T", &title, "-geometry", "40x10+30+40", "-e", "sleep", "20"]).spawn().unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let window = loop {
            match windows().into_iter().find(|w| w.title == title) {
                Some(window) => break window,
                None => assert!(Instant::now() < until, "{:?}", windows()),
            }
        };
        assert_eq!((window.program.as_str(), process_of(window.handle)), ("xterm", Some(child.id())));
        assert!(window_is_there(window.handle) && window_size("xterm", &title).is_some_and(|s| s.0 > 200));
        while in_front().as_deref() != Some(&title) {
            assert!(Instant::now() < until, "{:?}", in_front());
        }
        assert_eq!((front_window(), game_in_front()), (Some(window.handle), None));
        child.kill().unwrap();
        child.wait().unwrap();
        while window_is_there(window.handle) {
            assert!(Instant::now() < until);
        }
    }
}
