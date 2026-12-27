//! What there is to capture: the displays and the windows.

use umbercast_core::project::Size;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, GlobalFree, HANDLE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmGetWindowAttribute, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{ClientToScreen, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId, GetStartupInfoW, STARTF_USESHOWWINDOW, STARTUPINFOW, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, MONITORINFOF_PRIMARY, SHOW_WINDOW_CMD, SPI_GETCLIENTAREAANIMATION, SW_FORCEMINIMIZE, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNA, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, SystemParametersInfoW, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    WS_CAPTION, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

use crate::{narrow, wide};

#[derive(Clone, Debug)]
pub struct Display {
    pub handle: isize,
    /// `\\.\DISPLAY1`
    pub device: String,
    pub label: String,
    pub size: Size,
    pub primary: bool,
}

/// `Windows 11 (10.0.26200)`
pub fn system() -> String {
    let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // It cannot fail.
    _ = unsafe { RtlGetVersion(&mut version) };
    // Windows 11 still says that it is the version 10.
    let name = if version.dwBuildNumber >= 22000 { "11" } else { "10" };
    format!("Windows {name} ({}.{}.{})", version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber)
}

/// The displays, the primary one first.
pub fn displays() -> Vec<Display> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // The list is that of the caller, who waits.
        unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(monitor) };
        true.into()
    }
    let mut monitors: Vec<HMONITOR> = Vec::new();
    _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut monitors as isize)) };
    let mut out: Vec<Display> = monitors.into_iter().filter_map(display).collect();
    out.sort_by_key(|d| (!d.primary, d.device.clone()));
    out
}

fn display(monitor: HMONITOR) -> Option<Display> {
    let mut info = MONITORINFOEXW { monitorInfo: MONITORINFO { cbSize: size_of::<MONITORINFOEXW>() as u32, ..Default::default() }, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.ok().ok()?;
    let r = info.monitorInfo.rcMonitor;
    let size = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
    let device = narrow(&info.szDevice);
    let mut screen = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    let named = unsafe { EnumDisplayDevicesW(PCWSTR(wide(&device).as_ptr()), 0, &mut screen, 0) }.as_bool();
    let name = if named { narrow(&screen.DeviceString) } else { String::new() };
    let number = device.trim_start_matches(r"\\.\DISPLAY");
    let name = if name.is_empty() || name.starts_with("Generic") { format!("Display {number}") } else { format!("Display {number}: {name}") };
    Some(Display { handle: monitor.0 as isize, label: format!("{name} ({}×{})", size.0, size.1), device, size, primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0 })
}

/// The display that Windows itself calls so, or the primary one for nothing.
pub fn display_called(interface: &str) -> Option<String> {
    /// `EDD_GET_DEVICE_INTERFACE_NAME`
    const INTERFACE: u32 = 1;
    let is = |display: &Display| {
        let mut screen = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let named = unsafe { EnumDisplayDevicesW(PCWSTR(wide(&display.device).as_ptr()), 0, &mut screen, INTERFACE) }.as_bool();
        named && narrow(&screen.DeviceID).eq_ignore_ascii_case(interface)
    };
    displays().into_iter().find(|d| interface.is_empty() || is(d)).map(|d| d.device)
}

/// How large a window is that is there now and not minimized, without its shadow.
pub fn window_size(program: &str, title: &str) -> Option<Size> {
    let window = HWND(find_window(&windows(), program, title)? as _);
    let mut r = RECT::default();
    unsafe {
        DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32).ok()?;
        (!IsIconic(window).as_bool()).then(|| ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub handle: isize,
    /// The file name of its program.
    pub program: String,
    pub title: String,
}

/// The windows that can be seen or are minimized, the topmost first. Not Umbercast's own.
pub fn windows() -> Vec<Window> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut all as isize)) };
    all.into_iter().filter_map(window).collect()
}

fn window(window: HWND) -> Option<Window> {
    unsafe {
        if !IsWindowVisible(window).as_bool() || GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return None;
        }
        // On another virtual desktop, or an app that Windows keeps ready.
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4).is_ok() && cloaked != 0 {
            return None;
        }
        let mut title = [0; 512];
        let long = GetWindowTextW(window, &mut title) as usize;
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        if long == 0 || process == GetCurrentProcessId() {
            return None;
        }
        Some(Window { handle: window.0 as isize, program: program(process)?, title: String::from_utf16_lossy(&title[..long]) })
    }
}

/// The title of the window that the user works with. Nothing if that is Umbercast, or if there is none.
pub fn in_front() -> Option<String> {
    let (mut title, mut process) = ([0; 512], 0);
    unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, Some(&mut process));
        let long = GetWindowTextW(window, &mut title) as usize;
        (process != 0 && process != GetCurrentProcessId()).then(|| String::from_utf16_lossy(&title[..long]))
    }
}

/// The window that the user works with, unless it is one of Umbercast or of Windows itself.
pub fn front_window() -> Option<isize> {
    let front = window(unsafe { GetForegroundWindow() })?;
    (!front.program.eq_ignore_ascii_case("explorer.exe")).then_some(front.handle)
}

/// Gives a window of ours the keyboard back, which a page in it had.
pub fn take_keyboard(window: isize) {
    _ = unsafe { SetFocus(Some(HWND(window as _))) };
}

/// The window that the user works with, if that is a game which fills its display.
pub fn game_in_front() -> Option<isize> {
    unsafe {
        let front = GetForegroundWindow();
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST), &mut info).ok().ok()?;
        game(front, info.rcMonitor)
    }
}

fn game(front: HWND, display: RECT) -> Option<isize> {
    unsafe {
        let (mut inside, mut corner) = (RECT::default(), POINT::default());
        GetClientRect(front, &mut inside).ok()?;
        ClientToScreen(front, &mut corner).ok().ok()?;
        // If the taskbar hides itself, any window that is maximized is as large.
        let framed = GetWindowLongW(front, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 && IsZoomed(front).as_bool();
        if framed || !fills(inside, corner, display) {
            return None;
        }
        window(front).filter(|w| is_game(&w.program)).map(|w| w.handle)
    }
}

fn fills(inside: RECT, corner: POINT, display: RECT) -> bool {
    inside.right > 0 && corner.x <= display.left && corner.y <= display.top && corner.x + inside.right >= display.right && corner.y + inside.bottom >= display.bottom
}

/// Programs that also fill displays, and are no games. What is in them is nobody's business.
const NO_GAMES: [&str; 57] = [
    // Of Windows.
    "explorer", "applicationframehost", "lockapp", "logonui", "searchhost", "searchapp", "startmenuexperiencehost", "shellexperiencehost", "textinputhost", "systemsettings", "taskmgr", "snippingtool", "screenclippinghost", "screensketch", "photos", "mstsc",
    // Browsers.
    "chrome", "msedge", "firefox", "opera", "opera_gx", "brave", "vivaldi", "arc", "zen", "librewolf", "waterfox", "iexplore",
    // Videos and music.
    "vlc", "mpc-hc64", "mpc-be64", "mpv", "potplayermini64", "wmplayer", "microsoft.media.player", "spotify", "plex",
    // Chats and calls.
    "discord", "slack", "ms-teams", "teams", "zoom", "whatsapp", "telegram", "signal",
    // Work.
    "powerpnt", "winword", "excel", "acrobat", "acrord32", "code", "devenv", "windowsterminal",
    // Shops for games, and programs that record.
    "steam", "steamwebhelper", "epicgameslauncher", "obs64",
];

fn is_game(program: &str) -> bool {
    let name = program.to_lowercase();
    !NO_GAMES.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}

/// The process of a window. Of a program that is several, the first, which began the others.
pub fn process_of(window: isize) -> Option<u32> {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(HWND(window as _), Some(&mut process)) };
    let all = processes();
    let mut found = all.iter().find(|p| p.th32ProcessID == process)?;
    // Not for ever: numbers are used again, so there can be a ring.
    for _ in 0..16 {
        let Some(parent) = all.iter().find(|p| p.th32ProcessID == found.th32ParentProcessID && p.szExeFile == found.szExeFile) else { break };
        found = parent;
    }
    Some(found.th32ProcessID)
}

fn processes() -> Vec<PROCESSENTRY32W> {
    let mut all = Vec::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut one = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut one);
        while more.is_ok() {
            all.push(one);
            more = Process32NextW(list, &mut one);
        }
        _ = CloseHandle(list);
    }
    // What is after the end of a name is left from another.
    for one in &mut all {
        let long = one.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
        one.szExeFile[long..].fill(0);
    }
    all
}

fn program(process: u32) -> Option<String> {
    // Some games, or what guards them, let nobody ask them. Their names are no secret all the same.
    let listed = || processes().iter().find(|p| p.th32ProcessID == process).map(|p| narrow(&p.szExeFile));
    asked(process).or_else(listed)
}

fn asked(process: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let (mut path, mut long) = ([0; 1024], 1024);
        let found = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut long);
        _ = CloseHandle(handle);
        found.ok()?;
        let path = String::from_utf16_lossy(&path[..long as usize]);
        path.rsplit('\\').next().map(str::to_owned)
    }
}

/// The window of `program` with this title or, since titles change with what is open, any of its windows.
pub fn find_window(list: &[Window], program: &str, title: &str) -> Option<isize> {
    let mut same = list.iter().filter(|w| w.program.eq_ignore_ascii_case(program));
    // Of apps from the store, Windows only says that they are in its frame: another would be another app.
    let frame = program.eq_ignore_ascii_case("ApplicationFrameHost.exe");
    same.clone().find(|w| w.title == title).or_else(|| same.next().filter(|_| !frame)).map(|w| w.handle)
}

pub fn display_is_there(handle: isize) -> bool {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(HMONITOR(handle as _), &mut info) }.as_bool()
}

pub fn window_is_there(handle: isize) -> bool {
    unsafe { IsWindow(Some(HWND(handle as _))) }.as_bool()
}

/// Gives the title bar of a window the colours of what is below it. Windows 10 only makes it dark.
pub fn dress(handle: isize, bar: [u8; 3], text: [u8; 3], dark: bool) {
    let dark = u32::from(dark);
    let color = |[r, g, b]: [u8; 3]| u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16;
    for (what, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, dark), (DWMWA_CAPTION_COLOR, color(bar)), (DWMWA_TEXT_COLOR, color(text)), (DWMWA_BORDER_COLOR, color(bar))] {
        _ = unsafe { DwmSetWindowAttribute(HWND(handle as _), what, (&raw const value).cast(), 4) };
    }
}

/// Puts a window where it was the last time, `at` its corner. All of it is then on one of the displays that are
/// there now, so on a smaller one it becomes smaller.
pub fn settle(handle: isize, at: Option<(i32, i32)>) {
    let window = HWND(handle as _);
    let quietly = SWP_NOZORDER | SWP_NOACTIVATE;
    if let Some((x, y)) = at {
        // At first only there: with another display, it can get another scale, and with that another size.
        _ = unsafe { SetWindowPos(window, None, x, y, 0, 0, SWP_NOSIZE | quietly) };
    }
    let mut now = RECT::default();
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if unsafe { GetWindowRect(window, &mut now) }.is_err() || !unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) }.as_bool() {
        return;
    }
    let sides = |r: RECT| [r.left, r.top, r.right, r.bottom];
    let to = within(sides(now), sides(info.rcWork));
    if to != sides(now) {
        _ = unsafe { SetWindowPos(window, None, to[0], to[1], to[2] - to[0], to[3] - to[1], quietly) };
    }
}

/// Moves something until it is in `room`, and makes it smaller if it has to be. Both are left, top, right and bottom.
fn within(it: [i32; 4], room: [i32; 4]) -> [i32; 4] {
    // Windows draws nothing in the outermost pixels of a window, except at the top.
    const EDGE: i32 = 12;
    let along = |n: usize, least: i32, most: i32| {
        let size = (it[n + 2] - it[n]).min(most - least);
        let from = it[n].clamp(least, most - size);
        (from, from + size)
    };
    let ((left, right), (top, bottom)) = (along(0, room[0] - EDGE, room[2] + EDGE), along(1, room[1], room[3] + EDGE));
    [left, top, right, bottom]
}

/// Whether the user wants things to move in windows: Windows' settings, Accessibility, Visual effects.
pub fn animations() -> bool {
    let mut on = BOOL::from(true);
    _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), Default::default()) };
    on.as_bool()
}

/// Leaves a window of Umbercast out of what is captured, or no longer does.
pub fn hide_from_capture(handle: isize, hide: bool) {
    // Before Windows 10 2004 it stays in: nothing to be done about it.
    _ = unsafe { SetWindowDisplayAffinity(HWND(handle as _), if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE }) };
}

/// Puts a secret where the user can paste it from. Windows neither keeps it in its history nor sends it to other
/// computers of the user, and programs that follow what is copied are asked not to look.
pub fn copy_secret(text: &str) {
    let put = |format: u32, bytes: &[u8]| unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return };
        let there = GlobalLock(memory).cast::<u8>();
        if !there.is_null() {
            there.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            _ = GlobalUnlock(memory);
        }
        // Windows owns it from here on, unless it does not want it.
        if SetClipboardData(format, Some(HANDLE(memory.0))).is_err() {
            _ = GlobalFree(Some(memory));
        }
    };
    unsafe {
        // Another program may have it for a moment.
        if !(0..20).any(|_| OpenClipboard(None).is_ok() || { std::thread::sleep(std::time::Duration::from_millis(10)); false }) {
            return;
        }
        _ = EmptyClipboard();
        for keep_out in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
            put(RegisterClipboardFormatW(keep_out), &0u32.to_le_bytes());
        }
        put(u32::from(CF_UNICODETEXT.0), &wide(text).iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<_>>());
        _ = CloseClipboard();
    }
}

/// Whether this is the first Umbercast with this `name`; it is until it ends.
pub fn only_one(name: &str) -> bool {
    let Ok(first) = (unsafe { CreateMutexW(None, false, &HSTRING::from(name)) }) else { return false };
    let taken = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if taken {
        // Kept, it would still be there once the other has ended. The first one's is closed by Windows.
        _ = unsafe { CloseHandle(first) };
    }
    !taken
}

/// How the window should begin, as a shortcut or another program asks for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Begin {
    InFront,
    /// Seen, but what the user types still goes where it went.
    Behind,
    Minimized,
}

pub fn begin() -> Begin {
    let mut asked = STARTUPINFOW::default();
    unsafe { GetStartupInfoW(&mut asked) };
    if !asked.dwFlags.contains(STARTF_USESHOWWINDOW) {
        return Begin::InFront;
    }
    match SHOW_WINDOW_CMD(asked.wShowWindow.into()) {
        SW_SHOWNOACTIVATE | SW_SHOWNA => Begin::Behind,
        SW_MINIMIZE | SW_SHOWMINIMIZED | SW_SHOWMINNOACTIVE | SW_FORCEMINIMIZE => Begin::Minimized,
        _ => Begin::InFront,
    }
}

/// Brings the window with this title to the front.
pub fn bring_up(title: &str) {
    unsafe {
        if let Ok(window) = FindWindowW(None, &HSTRING::from(title)) {
            raise(window.0 as isize);
        }
    }
}

/// Brings a window to the front, also one that is hidden or minimized. One that fills its display goes on filling it.
pub fn raise(window: isize) {
    let window = HWND(window as _);
    unsafe {
        _ = ShowWindow(window, if IsIconic(window).as_bool() { SW_RESTORE } else { SW_SHOW });
        _ = SetForegroundWindow(window);
    }
}

/// Takes a window from the screen and from the taskbar.
pub fn hide(window: isize) {
    _ = unsafe { ShowWindow(HWND(window as _), SW_HIDE) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only this thread's idea of who has it: the windows are hidden, and the user's keyboard stays where it is.
    #[test]
    fn a_window_takes_the_keyboard_back_from_what_is_in_it() {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_CHILD, WS_EX_NOACTIVATE, WS_POPUP};
        let new = |style, more: WINDOW_EX_STYLE, parent| unsafe { CreateWindowExW(more, w!("STATIC"), None, style, 0, 0, 1, 1, parent, None, None, None) }.unwrap();
        let main = new(WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, None);
        let page = new(WS_CHILD, WINDOW_EX_STYLE::default(), Some(main));
        unsafe { SetFocus(Some(page)) }.unwrap_or_default();
        assert_eq!(unsafe { GetFocus() }, page);
        take_keyboard(main.0 as isize);
        assert_eq!(unsafe { GetFocus() }, main);
        unsafe { DestroyWindow(main) }.unwrap();
    }

    #[test]
    fn a_window_comes_back_on_a_display_that_is_there() {
        let (first, tall) = ([0, 0, 1920, 1032], [1920, -1393, 3020, 2375]);
        assert_eq!(within([100, 100, 1380, 900], first), [100, 100, 1380, 900], "where it was");
        assert_eq!(within([-8, 0, 960, 1040], first), [-8, 0, 960, 1040], "at the edge, as Windows puts it");
        assert_eq!(within([2200, 500, 3480, 1300], first), [652, 244, 1932, 1044], "its display is gone");
        assert_eq!(within([2000, -900, 3920, 300], tall), [1908, -900, 3032, 300], "it is not as wide");
        assert_eq!(within([-5000, -5000, 5000, 5000], tall), [1908, -1393, 3032, 2387]);
    }

    #[test]
    fn a_window_is_found_again_by_title_and_then_by_program() {
        let window = |handle, program: &str, title: &str| Window { handle, program: program.into(), title: title.into() };
        let list = [window(1, "game.exe", "Lobby"), window(2, "game.exe", "Level 1"), window(3, "other.exe", "Level 1")];
        assert_eq!(find_window(&list, "Game.exe", "Level 1"), Some(2));
        assert_eq!(find_window(&list, "game.exe", "Level 9"), Some(1));
        assert_eq!(find_window(&list, "gone.exe", "Level 1"), None);
        let apps = [window(4, "ApplicationFrameHost.exe", "Mail"), window(5, "ApplicationFrameHost.exe", "Calculator")];
        assert_eq!(find_window(&apps, "ApplicationFrameHost.exe", "Calculator"), Some(5));
        assert_eq!(find_window(&apps[..1], "ApplicationFrameHost.exe", "Calculator"), None, "mail is nobody's business");
    }

    #[test]
    fn a_game_fills_its_display_and_is_no_browser() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let (second, at) = (rect(2560, 0, 4480, 1080), |x, y| POINT { x, y });
        assert!(fills(rect(0, 0, 1920, 1080), at(2560, 0), second));
        // Some are a little larger.
        assert!(fills(rect(0, 0, 1922, 1082), at(2559, -1), second));
        assert!(!fills(rect(0, 0, 1920, 1040), at(2560, 0), second), "the taskbar is seen");
        assert!(!fills(rect(0, 0, 1920, 1080), at(2560, 30), second) && !fills(rect(0, 0, 0, 0), at(0, 0), rect(0, 0, 0, 0)));
        assert!(is_game("Witcher3.exe") && is_game("chrome-dino.exe"));
        assert!(["Chrome.exe", "msedge.exe", "Discord.exe", "explorer.exe", "LockApp.exe"].iter().all(|p| !is_game(p)));
        // Of every process there is a name, whether or not it may be asked.
        let own = std::process::id();
        assert_eq!(processes().iter().find(|p| p.th32ProcessID == own).map(|p| narrow(&p.szExeFile)), asked(own));
    }

    /// Not a test, but the other program of the next one.
    #[test]
    #[ignore = "opens a window beside all displays for the test after this"]
    fn another_program() {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_EX_NOACTIVATE, WS_POPUP, WS_VISIBLE};
        let Ok(title) = std::env::var("UMBERCAST_WINDOW") else { return };
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        unsafe { CreateWindowExW(WS_EX_NOACTIVATE, windows::core::w!("STATIC"), PCWSTR(title.as_ptr()), WS_POPUP | WS_VISIBLE, -30_000, -30_000, 640, 360, None, None, None, None).unwrap() };
        std::thread::sleep(std::time::Duration::from_secs(20));
    }

    #[test]
    #[ignore = "opens a window of another program for a moment, beside all displays"]
    fn a_game_of_another_program_is_found_and_shown() {
        use crate::{capture::{Capture, Target}, gpu::Gpu};
        let (me, title) = (std::env::current_exe().unwrap(), format!("Game {}", std::process::id()));
        let mut child = std::process::Command::new(&me).args(["--ignored", "--exact", "desk::tests::another_program"]).env("UMBERCAST_WINDOW", &title).stdout(std::process::Stdio::null()).spawn().unwrap();
        let program = me.file_name().unwrap().to_str().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let own = |list: Vec<Window>| list.into_iter().filter(|w| w.title == title).collect::<Vec<_>>();
        let list = loop {
            let list = own(windows());
            if !list.is_empty() || std::time::Instant::now() > until {
                break list;
            }
        };
        let window = find_window(&list, program, &title).expect("its window");
        let place = RECT { left: -30_000, top: -30_000, right: -29_360, bottom: -29_640 };
        assert_eq!(game(HWND(window as _), place), Some(window));
        assert_eq!(game(HWND(window as _), RECT { right: -29_000, ..place }), None, "a part of a display");
        let capture = Capture::start(&Gpu::new().unwrap(), Target::Window(window), true).unwrap();
        assert_eq!(capture.picture().unwrap().size, (640, 360));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(capture.ended() && !window_is_there(window) && own(windows()).is_empty());
    }

    /// Only alone: it gives this program a place of its own first, so that the user's clipboard stays as it is.
    #[test]
    #[ignore = "only alone"]
    fn a_copied_password_can_be_pasted_and_asks_not_to_be_kept() {
        use windows::Win32::System::DataExchange::{GetClipboardData, IsClipboardFormatAvailable};
        use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, SetProcessWindowStation, SetThreadDesktop};
        let all = 0x1000_0000;
        unsafe {
            let station = CreateWindowStationW(None, 0, all, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            let desktop = CreateDesktopW(w!("Umbercast test"), None, None, DESKTOP_CONTROL_FLAGS(0), all, None).unwrap();
            SetThreadDesktop(desktop).unwrap();
            copy_secret("pass wörd");
            for asks in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
                IsClipboardFormatAvailable(RegisterClipboardFormatW(asks)).unwrap();
            }
            OpenClipboard(None).unwrap();
            let there = GetClipboardData(CF_UNICODETEXT.0.into()).unwrap();
            let text = PCWSTR(GlobalLock(windows::Win32::Foundation::HGLOBAL(there.0)).cast()).to_string().unwrap();
            assert_eq!(text, "pass wörd");
        }
    }

    /// On a desktop of its own, so that nothing is seen and the user's keyboard stays where it is.
    #[test]
    fn a_hidden_window_comes_back_as_it_was() {
        use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS, SetThreadDesktop};
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, SW_MAXIMIZE, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        std::thread::spawn(|| unsafe {
            let desktop = CreateDesktopW(w!("Umbercast test of windows"), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1000_0000, None).unwrap();
            SetThreadDesktop(desktop).unwrap();
            let window = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), None, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 300, 200, None, None, None, None).unwrap();
            let is = || (IsWindowVisible(window).as_bool(), IsIconic(window).as_bool(), IsZoomed(window).as_bool());
            for full in [false, true] {
                _ = ShowWindow(window, if full { SW_MAXIMIZE } else { SW_RESTORE });
                _ = ShowWindow(window, SW_MINIMIZE);
                hide(window.0 as isize);
                assert_eq!(is(), (false, true, false));
                raise(window.0 as isize);
                assert_eq!(is(), (true, false, full), "as it was before");
                raise(window.0 as isize);
                assert_eq!(is(), (true, false, full), "and stays so when it is there already");
            }
            DestroyWindow(window).unwrap();
        }).join().unwrap();
    }

    #[test]
    fn the_second_one_knows_that_it_is() {
        let name = format!("Umbercast-test-{}", std::process::id());
        assert!(only_one(&name) && !only_one(&name));
    }

    #[test]
    fn there_is_a_display() {
        let displays = displays();
        assert!(displays[0].primary && displays[0].size.0 > 0 && displays[0].label.contains('×'), "{displays:?}");
    }
}
