//! When the computer goes to sleep, and when Windows ends.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Power::{PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest};
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, NORMAL_PRIORITY_CLASS, POWER_REQUEST_CONTEXT_SIMPLE_STRING, PROCESS_CREATION_FLAGS, REASON_CONTEXT, REASON_CONTEXT_0, SetPriorityClass,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, SW_SHOWMINNOACTIVE, ShowWindow, TranslateMessage, WM_ENDSESSION, WM_NCDESTROY, WM_QUERYENDSESSION};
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

/// Goes before games and other programs for as long as somebody has it. Without that, a game that wants all of the processor
/// leaves too little for an encoder that works there, and most pictures are lost.
pub struct First(());

/// How many there are, and whether that has changed anything.
static FIRST: Mutex<(usize, bool)> = Mutex::new((0, false));

impl First {
    pub fn hold() -> Self {
        let mut first = FIRST.lock().unwrap();
        first.0 += 1;
        // If the user chose another one for this program, it stays.
        if first.0 == 1 && unsafe { GetPriorityClass(GetCurrentProcess()) } == NORMAL_PRIORITY_CLASS.0 {
            first.1 = unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) }.is_ok();
        }
        Self(())
    }

    /// What a program is started with that belongs to it now: programs do not hand on that they go first.
    pub(crate) fn flags() -> PROCESS_CREATION_FLAGS {
        if FIRST.lock().unwrap().1 { ABOVE_NORMAL_PRIORITY_CLASS } else { PROCESS_CREATION_FLAGS(0) }
    }
}

impl Drop for First {
    fn drop(&mut self) {
        let mut first = FIRST.lock().unwrap();
        first.0 -= 1;
        if first.0 == 0 && std::mem::take(&mut first.1) {
            _ = unsafe { SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) };
        }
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
            // Without a reason, Windows ends a program that takes longer than five seconds; and also one whose window is nowhere, as
            // when it is an icon beside the clock.
            if !unsafe { IsWindowVisible(window) }.as_bool() {
                _ = unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
            }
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
    use windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;

    use super::*;

    /// On a desktop of its own, so that nothing is seen.
    #[test]
    fn a_hidden_window_gets_time_to_finish_as_well() {
        use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS, SetThreadDesktop};
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, IsIconic, SW_HIDE, SW_MINIMIZE, SendMessageW, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        std::thread::spawn(|| unsafe {
            let desktop = CreateDesktopW(w!("Umbercast test of the end"), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1000_0000, None).unwrap();
            SetThreadDesktop(desktop).unwrap();
            let window = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), None, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 300, 200, None, None, None, None).unwrap();
            let finished = std::rc::Rc::new(std::cell::Cell::new(false));
            let to = finished.clone();
            at_the_end(window.0 as isize, move || to.set(true));
            _ = ShowWindow(window, SW_MINIMIZE);
            _ = ShowWindow(window, SW_HIDE);
            assert_eq!(SendMessageW(window, WM_QUERYENDSESSION, None, None), LRESULT(1));
            assert!(IsWindowVisible(window).as_bool() && IsIconic(window).as_bool() && !finished.get());
            SendMessageW(window, WM_ENDSESSION, Some(WPARAM(1)), None);
            assert!(finished.get());
            DestroyWindow(window).unwrap();
        }).join().unwrap();
    }

    #[test]
    fn it_goes_first_until_the_last_one_is_done() {
        let now = || PROCESS_CREATION_FLAGS(unsafe { GetPriorityClass(GetCurrentProcess()) });
        unsafe { SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) }.unwrap();
        let (stream, recording) = (First::hold(), First::hold());
        assert_eq!((now(), First::flags()), (ABOVE_NORMAL_PRIORITY_CLASS, ABOVE_NORMAL_PRIORITY_CLASS));
        drop(stream);
        assert_eq!(now(), ABOVE_NORMAL_PRIORITY_CLASS);
        drop(recording);
        assert_eq!((now(), First::flags()), (NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS(0)));
        // The user wants this one to wait for others, whatever it does.
        unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) }.unwrap();
        drop(First::hold());
        assert_eq!((now(), First::flags()), (BELOW_NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS(0)));
        unsafe { SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) }.unwrap();
    }

    #[test]
    fn windows_is_asked_to_stay_awake() {
        let awake = Awake::new("A test of Umbercast");
        let request = awake.0.unwrap();
        // It can be asked again, and taken back.
        unsafe { PowerSetRequest(request, PowerRequestDisplayRequired) }.unwrap();
        unsafe { windows::Win32::System::Power::PowerClearRequest(request, PowerRequestDisplayRequired) }.unwrap();
    }
}
