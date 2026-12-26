//! What is open on a desktop: displays, windows, and Umbercast itself. And how much room there is on a disk.

use std::env;
use std::ffi::CString;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use umbercast_core::project::Size;

#[derive(Clone, Debug)]
pub struct Display {
    pub handle: isize,
    /// `DP-1`
    pub device: String,
    pub label: String,
    pub size: Size,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub handle: isize,
    /// The file name of its program.
    pub program: String,
    pub title: String,
}

/// The window of `program` with this title or, since titles change with what is open, any of its windows.
pub fn find_window(list: &[Window], program: &str, title: &str) -> Option<isize> {
    let mut same = list.iter().filter(|w| w.program.eq_ignore_ascii_case(program));
    same.clone().find(|w| w.title == title).or_else(|| same.next()).map(|w| w.handle)
}

/// Whether something at this place is as large as this display, or larger.
pub(crate) fn fills(at: [i32; 2], size: Size, corner: [i32; 2], display: Size) -> bool {
    at[0] <= corner[0] && at[1] <= corner[1] && at[0] + size.0 as i32 >= corner[0] + display.0 as i32 && at[1] + size.1 as i32 >= corner[1] + display.1 as i32
}

/// Puts a secret where the user can paste it from. Programs that keep what was copied are asked not to.
pub fn copy_secret(text: &str) {
    #[cfg(target_os = "macos")]
    use arboard::SetExtApple;
    #[cfg(target_os = "linux")]
    use arboard::SetExtLinux;
    // On Linux, a program itself hands out what was copied from it: for as long as this is there.
    static KEPT: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap();
    if kept.is_none() {
        *kept = arboard::Clipboard::new().ok();
    }
    _ = kept.as_mut().map(|c| c.set().exclude_from_history().text(text));
}

/// Whether this is the first Umbercast with this `name`; it is until it ends.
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

/// How much room there is where `folder` is, in bytes.
pub fn room(folder: &Path) -> Option<u64> {
    let folder = CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut about: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(folder.as_ptr(), &mut about) } == 0).then(|| about.f_bavail as u64 * about.f_frsize as u64)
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
    fn what_fills_a_display_is_as_large() {
        let second = ([2560, 0], (1920, 1080));
        assert!(fills([2560, 0], (1920, 1080), second.0, second.1) && fills([2559, -1], (1922, 1082), second.0, second.1));
        assert!(!fills([2560, 0], (1920, 1040), second.0, second.1) && !fills([2560, 30], (1920, 1080), second.0, second.1));
    }

    #[test]
    fn there_is_room_where_there_is_a_folder() {
        assert!(room(Path::new("/")).unwrap() > 0 && room(Path::new("/no such folder")).is_none());
    }

    #[test]
    fn the_second_one_knows_that_it_is() {
        let name = format!("Umbercast-test-{}", std::process::id());
        assert!(only_one(&name) && !only_one(&name));
    }
}
