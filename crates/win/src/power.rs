//! When the computer goes to sleep, and when Windows ends.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Power::{PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest};
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WM_ENDSESSION, WM_NCDESTROY, WM_QUERYENDSESSION};
use windows::core::{PWSTR, w};

/// Keeps the computer and its displays awake, for as long as somebody has it.
pub struct Awake(Option<HANDLE>);

// A handle belongs to the program, not to a thread.
unsafe impl Send for Awake {}
unsafe impl Sync for Awake {}

impl Awake {
    /// Windows shows `why` to those who ask what keeps it awake.
    pub fn new(why: &str) -> Self {
        let mut why = crate::wide(why);
        let reason = REASON_CONTEXT { Version: POWER_REQUEST_CONTEXT_VERSION, Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING, Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(why.as_mut_ptr()) } };
        let request = unsafe { PowerCreateRequest(&reason) }.ok();
        for what in [PowerRequestSystemRequired, PowerRequestDisplayRequired] {
            request.into_iter().for_each(|request| _ = unsafe { PowerSetRequest(request, what) });
        }
        Self(request)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.0.into_iter().for_each(|request| _ = unsafe { CloseHandle(request) });
    }
}

type Finish = Box<dyn Fn()>;

/// Calls `finish` when Windows shuts down or the user logs off. The program may be gone as soon as it returns.
pub fn at_the_end(window: isize, finish: impl Fn() + 'static) {
    let finish: Box<Finish> = Box::new(Box::new(finish));
    _ = unsafe { SetWindowSubclass(HWND(window as _), Some(look), 1, Box::into_raw(finish) as usize) };
}

unsafe extern "system" fn look(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, finish: usize) -> LRESULT {
    match message {
        WM_QUERYENDSESSION => {
            // Without a reason, Windows ends a program that takes longer than five seconds.
            _ = unsafe { ShutdownBlockReasonCreate(window, w!("Finishing what is recorded")) };
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            if w.0 != 0 {
                unsafe { (*(finish as *const Finish))() };
            }
            _ = unsafe { ShutdownBlockReasonDestroy(window) };
            return LRESULT(0);
        }
        // Nothing comes after it.
        WM_NCDESTROY => drop(unsafe { Box::from_raw(finish as *mut Finish) }),
        _ => {}
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}

/// Goes on with what comes for the windows of this thread, until it is `done` or that takes `long`.
pub fn go_on(long: Duration, done: impl Fn() -> bool) {
    let until = Instant::now() + long;
    while !done() && Instant::now() < until {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_asked_to_stay_awake() {
        let awake = Awake::new("A test of Umbercast");
        let request = awake.0.unwrap();
        // It can be asked again, and taken back.
        unsafe { PowerSetRequest(request, PowerRequestDisplayRequired) }.unwrap();
        unsafe { windows::Win32::System::Power::PowerClearRequest(request, PowerRequestDisplayRequired) }.unwrap();
    }
}
