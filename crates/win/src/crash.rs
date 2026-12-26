//! When the program ends because of an error that nobody caught, as one in a driver: what it was, and where.

use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, RtlCaptureStackBackTrace, SetUnhandledExceptionFilter};
use windows::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW};
use windows::core::PCWSTR;

use crate::narrow;

type Tell = Box<dyn Fn(&str, &str, &[String]) + Send + Sync>;
static TELL: OnceLock<Tell> = OnceLock::new();

/// From now on `tell` hears of it, once: what happened, where, and who called that.
pub fn watch(tell: impl Fn(&str, &str, &[String]) + Send + Sync + 'static) {
    _ = TELL.set(Box::new(tell));
    unsafe { SetUnhandledExceptionFilter(Some(last)) };
}

unsafe extern "system" fn last(what: *const EXCEPTION_POINTERS) -> i32 {
    let (code, at) = unsafe { (*what).ExceptionRecord.as_ref() }.map_or((0, 0), |record| (record.ExceptionCode.0 as u32, record.ExceptionAddress as usize));
    let from = stack();
    let (done, wait) = channel();
    // This thread may have no stack left, or hold what is needed for it. If the other one cannot do it either, the
    // program should still end.
    let told = thread::Builder::new().spawn(move || {
        let what = match code {
            0xC000_0005 => "it used memory that is not its own".into(),
            0xC000_00FD => "a stack is full".into(),
            0xC000_001D => "this processor does not know an instruction".into(),
            code => format!("error 0x{code:08X}"),
        };
        if let Some(tell) = TELL.get() {
            tell(&what, &place(at), &from.into_iter().take_while(|at| *at != 0).map(place).collect::<Vec<_>>());
        }
        _ = done.send(());
    });
    if told.is_ok() {
        _ = wait.recv_timeout(Duration::from_secs(5));
    }
    // Windows goes on as if nobody had looked.
    0
}

fn stack() -> [usize; 48] {
    let mut from = [std::ptr::null_mut::<c_void>(); 48];
    unsafe { RtlCaptureStackBackTrace(1, &mut from, None) };
    from.map(|at| at as usize)
}

/// Who called this, the last one first.
pub fn callers() -> Vec<String> {
    stack().into_iter().take_while(|at| *at != 0).map(place).collect()
}

/// `Umbercast.exe+0x1a2b3c`: which file the code is from and where in it. With the file of the symbols that belongs to it
/// this can be turned into a line.
fn place(at: usize) -> String {
    let (mut module, mut file) = (HMODULE::default(), [0u16; 512]);
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, PCWSTR(at as *const u16), &mut module) }.is_err() {
        return format!("0x{at:x}");
    }
    unsafe { GetModuleFileNameW(Some(module), &mut file) };
    let file = narrow(&file);
    let name = Path::new(&file).file_name().unwrap_or_default().to_string_lossy();
    format!("{name}+0x{:x}", at - module.0 as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callers_are_named_by_their_file() {
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy();
        assert!(callers()[0].starts_with(&format!("{me}+0x")), "{:?}", callers());
        assert_eq!(place(1), "0x1");
    }

    #[test]
    fn an_error_outside_of_rust_is_heard_of() {
        const CHILD: &str = "UMBERCAST_TEST_FAULT";
        if std::env::var_os(CHILD).is_some() {
            watch(|what, place, from| eprintln!("{what} at {place}, {}", from.len()));
            unsafe { std::ptr::without_provenance::<u8>(8).read_volatile() };
        }
        let me = std::env::current_exe().unwrap();
        let ended = std::process::Command::new(&me).args(["--exact", "--nocapture", "crash::tests::an_error_outside_of_rust_is_heard_of"]).env(CHILD, "1").output().unwrap();
        let said = String::from_utf8_lossy(&ended.stderr);
        let place = format!("it used memory that is not its own at {}+0x", me.file_name().unwrap().to_string_lossy());
        assert!(!ended.status.success() && said.contains(&place), "{said}");
    }
}
