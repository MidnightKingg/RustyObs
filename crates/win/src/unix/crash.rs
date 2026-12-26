//! When the program ends because of an error that nobody caught, as one in a driver: what it was, and where.

use std::ffi::{CStr, c_int, c_void};
use std::io::{PipeReader, PipeWriter, Read, Write, pipe};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{mem, ptr, thread};

const SIGNALS: [c_int; 6] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT, libc::SIGTRAP];
const FRAMES: usize = 48;
const WORD: usize = size_of::<usize>();

/// What a thread that waits is told: the signal, whether the stack is full, where it was, and who called that.
type Report = [usize; 3 + FRAMES];

/// To the thread that waits, and back from it.
static BELL: OnceLock<(PipeWriter, PipeReader)> = OnceLock::new();

/// From now on `tell` hears of it, once: what happened, where, and who called that.
pub fn watch(tell: impl Fn(&str, &str, &[String]) + Send + Sync + 'static) {
    let (Ok((mut heard, ring)), Ok((wait, mut done))) = (pipe(), pipe()) else { return };
    // The first look at the stack loads what it needs, which would be too late in a crash.
    stack();
    // It is there before anything happens: where it crashes, memory may be broken and no thread can be made.
    let waits = thread::Builder::new().name("crash".into()).spawn(move || {
        let mut bytes = [0; size_of::<Report>()];
        if heard.read_exact(&mut bytes).is_err() {
            return;
        }
        let mut words = bytes.as_chunks::<WORD>().0.iter().map(|word| usize::from_ne_bytes(*word));
        let mut next = || words.next().unwrap_or_default();
        let what = match (next() as c_int, next() == 1) {
            (libc::SIGSEGV | libc::SIGBUS, true) => "a stack is full".into(),
            (libc::SIGSEGV | libc::SIGBUS, _) => "it used memory that is not its own".into(),
            (libc::SIGILL, _) => "this processor does not know an instruction".into(),
            (libc::SIGABRT | libc::SIGTRAP, _) => "a part of it found an error and ended it".into(),
            (signal, _) => format!("signal {signal}"),
        };
        let at = place(next());
        tell(&what, &at, &words.take_while(|at| *at != 0).map(place).collect::<Vec<_>>());
        _ = done.write_all(&[1]);
    });
    if waits.is_err() || BELL.set((ring, wait)).is_err() {
        return;
    }
    for signal in SIGNALS {
        let mut action: libc::sigaction = unsafe { mem::zeroed() };
        action.sa_sigaction = last as *const () as usize;
        // On the stack that Rust gives each of its threads for this, as the usual one may be full.
        action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        unsafe { libc::sigaction(signal, &action, ptr::null_mut()) };
    }
}

/// Runs in the middle of anything: it takes no memory and no lock.
unsafe extern "C" fn last(signal: c_int, info: *mut libc::siginfo_t, context: *mut c_void) {
    static ONCE: AtomicBool = AtomicBool::new(false);
    // A panic was told of already, and ends like this.
    let told = signal == libc::SIGABRT && thread::panicking();
    if let Some((ring, wait)) = BELL.get().filter(|_| !told) {
        let mut answer = libc::pollfd { fd: wait.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        if ONCE.swap(true, Ordering::Relaxed) {
            // The program ends as soon as the first one is told of.
            unsafe { libc::poll(&mut answer, 0, 10_000) };
        } else {
            let (at, top) = unsafe { registers(context) };
            // What was touched is just past the end of the stack.
            let full = at != 0 && unsafe { (*info).si_addr() as usize }.abs_diff(top) < 0x10000;
            let mut report: Report = [0; 3 + FRAMES];
            report[..3].copy_from_slice(&[signal as usize, full.into(), at]);
            report[3..].copy_from_slice(&stack());
            unsafe {
                libc::write(ring.as_raw_fd(), report.as_ptr().cast(), size_of::<Report>());
                libc::poll(&mut answer, 1, 5000);
            }
        }
    }
    // It comes again as soon as this returns, and then as if nobody had looked. The system keeps no copy of the memory:
    // stream keys and log-ins are in it.
    SIGNALS.iter().for_each(|signal| _ = unsafe { libc::signal(*signal, libc::SIG_DFL) });
    unsafe {
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
        #[cfg(target_os = "macos")]
        libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
        libc::raise(signal);
    }
}

/// Where a thread was, and the top of its stack.
unsafe fn registers(context: *mut c_void) -> (usize, usize) {
    #[cfg(target_os = "macos")]
    return unsafe { context.cast::<libc::ucontext_t>().as_ref().and_then(|c| c.uc_mcontext.as_ref()) }.map_or((0, 0), |all| {
        #[cfg(target_arch = "aarch64")]
        return (all.__ss.__pc as usize, all.__ss.__sp as usize);
        #[cfg(target_arch = "x86_64")]
        return (all.__ss.__rip as usize, all.__ss.__rsp as usize);
    });
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    return unsafe { context.cast::<libc::ucontext_t>().as_ref() }.map_or((0, 0), |c| {
        let all = &c.uc_mcontext.gregs;
        (all[libc::REG_RIP as usize] as usize, all[libc::REG_RSP as usize] as usize)
    });
    #[cfg(all(target_os = "linux", not(target_arch = "x86_64")))]
    {
        _ = context;
        (0, 0)
    }
}

fn stack() -> [usize; FRAMES] {
    let mut from = [ptr::null_mut::<c_void>(); FRAMES];
    unsafe { libc::backtrace(from.as_mut_ptr(), FRAMES as c_int) };
    from.map(|at| at as usize)
}

/// Who called this, the last one first.
pub fn callers() -> Vec<String> {
    stack().into_iter().take_while(|at| *at != 0).map(place).collect()
}

/// `umbercast+0x1a2b3c`: which file the code is from and where in it. With the file of the symbols that belongs to it
/// this can be turned into a line.
fn place(at: usize) -> String {
    let mut file: libc::Dl_info = unsafe { mem::zeroed() };
    if unsafe { libc::dladdr(at as *const c_void, &mut file) } == 0 || file.dli_fname.is_null() {
        return format!("0x{at:x}");
    }
    let name = unsafe { CStr::from_ptr(file.dli_fname) }.to_string_lossy();
    let name = Path::new(&*name).file_name().unwrap_or_default().to_string_lossy();
    format!("{name}+0x{:x}", at - file.dli_fbase as usize)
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
        use std::os::unix::process::ExitStatusExt;
        const CHILD: &str = "UMBERCAST_TEST_FAULT";
        if let Ok(how) = std::env::var(CHILD) {
            watch(|what, place, from| eprintln!("{what} at {place}, {}", from.len()));
            match how.as_str() {
                "memory" => _ = unsafe { ptr::without_provenance::<u8>(8).read_volatile() },
                "abort" => std::process::abort(),
                "sent" => _ = unsafe { libc::raise(libc::SIGSEGV) },
                _ => panic!("the hook tells of it"),
            }
        }
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_string_lossy();
        let memory = "it used memory that is not its own at ";
        let system = if cfg!(target_os = "macos") { "libsystem_kernel.dylib" } else { "libc.so.6" };
        for (how, place) in [("memory", format!("{memory}{name}+0x")), ("sent", format!("{memory}{system}+0x")), ("abort", format!("a part of it found an error and ended it at {system}+0x"))] {
            let ended = std::process::Command::new(&me).args(["--exact", "--nocapture", "crash::tests::an_error_outside_of_rust_is_heard_of"]).env(CHILD, how).output().unwrap();
            let said = String::from_utf8_lossy(&ended.stderr);
            assert!(!ended.status.success() && said.matches(&place).count() == 1, "{said}");
            assert!(!ended.status.core_dumped(), "the memory has the keys in it");
        }
    }
}
