//! What there is to capture: the displays and the windows.

use rusty_core::project::Size;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible, MONITORINFOF_PRIMARY, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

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

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub handle: isize,
    /// The file name of its program.
    pub program: String,
    pub title: String,
}

/// The windows that can be seen or are minimized, the topmost first. Not RustyObs' own.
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

fn program(process: u32) -> Option<String> {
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
    same.clone().find(|w| w.title == title).or_else(|| same.next()).map(|w| w.handle)
}

pub fn window_is_there(handle: isize) -> bool {
    unsafe { IsWindow(Some(HWND(handle as _))) }.as_bool()
}

/// Leaves a window of RustyObs out of what is captured, or no longer does.
pub fn hide_from_capture(handle: isize, hide: bool) {
    // Before Windows 10 2004 it stays in: nothing to be done about it.
    _ = unsafe { SetWindowDisplayAffinity(HWND(handle as _), if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE }) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_found_again_by_title_and_then_by_program() {
        let window = |handle, program: &str, title: &str| Window { handle, program: program.into(), title: title.into() };
        let list = [window(1, "game.exe", "Lobby"), window(2, "game.exe", "Level 1"), window(3, "other.exe", "Level 1")];
        assert_eq!(find_window(&list, "Game.exe", "Level 1"), Some(2));
        assert_eq!(find_window(&list, "game.exe", "Level 9"), Some(1));
        assert_eq!(find_window(&list, "gone.exe", "Level 1"), None);
    }

    #[test]
    fn there_is_a_display() {
        let displays = displays();
        assert!(displays[0].primary && displays[0].size.0 > 0 && displays[0].label.contains('×'), "{displays:?}");
    }
}
