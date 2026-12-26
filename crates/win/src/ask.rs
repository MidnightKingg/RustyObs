//! Asks the user for a file or a folder, in Windows' own way.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IShellItem, SIGDN_FILESYSPATH, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW, SW_SHOWNORMAL};
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

use crate::wide;

pub enum What {
    Folder,
    /// The name of the kind, and its endings: `*.png;*.jpg`.
    File(&'static str, &'static str),
    /// One or more of them.
    Files(&'static str, &'static str),
    /// Where to put a file: the name of the kind, its ending, and what the file is called at first.
    Save(&'static str, &'static str, String),
}

/// The answer comes when there is one; the window goes on meanwhile. If the user does not want to, the
/// channel closes without one.
pub fn ask(owner: isize, what: What) -> Receiver<Vec<PathBuf>> {
    let (tell, answer) = channel();
    thread::spawn(move || {
        if let Ok(paths) = show(owner, &what) {
            _ = tell.send(paths);
        }
    });
    answer
}

fn show(owner: isize, what: &What) -> Result<Vec<PathBuf>> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let answer = || -> Result<Vec<PathBuf>> {
            let dialog: IFileDialog = if let What::Save(..) = what { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)? } else { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)? };
            let options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
            match what {
                What::Folder => dialog.SetOptions(options | FOS_PICKFOLDERS)?,
                What::File(name, endings) | What::Files(name, endings) => {
                    let (name, endings) = (wide(name), wide(endings));
                    dialog.SetOptions(if let What::Files(..) = what { options | FOS_ALLOWMULTISELECT } else { options })?;
                    dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(endings.as_ptr()) }])?;
                }
                What::Save(name, ending, file) => {
                    let (name, all) = (wide(name), wide(&format!("*.{ending}")));
                    dialog.SetOptions(options | FOS_OVERWRITEPROMPT)?;
                    dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(all.as_ptr()) }])?;
                    dialog.SetDefaultExtension(&HSTRING::from(*ending))?;
                    dialog.SetFileName(&HSTRING::from(file))?;
                }
            }
            dialog.Show(Some(HWND(owner as _)))?;
            let path = |item: IShellItem| -> Result<PathBuf> {
                let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                let out = PathBuf::from(path.to_hstring().to_os_string());
                CoTaskMemFree(Some(path.0.cast()));
                Ok(out)
            };
            if let What::Files(..) = what {
                let all = dialog.cast::<IFileOpenDialog>()?.GetResults()?;
                return (0..all.GetCount()?).map(|n| path(all.GetItemAt(n)?)).collect();
            }
            Ok(vec![path(dialog.GetResult()?)?])
        }();
        CoUninitialize();
        answer
    }
}

/// Opens a folder in the Explorer.
pub fn open_folder(folder: &Path) {
    // Only if it is one: anything else would be started.
    if folder.is_dir() {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(folder), None, None, SW_SHOWNORMAL) };
    }
}

/// Where Windows keeps a user's films, or nothing.
pub fn videos() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok()?;
        let out = PathBuf::from(path.to_hstring().to_os_string());
        CoTaskMemFree(Some(path.0.cast()));
        Some(out)
    }
}

/// How much room there is where `folder` is, in bytes.
pub fn room(folder: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None).ok()? };
    Some(free)
}

/// Says something before there is a window to say it in.
pub fn tell(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Umbercast"), MB_OK | MB_ICONWARNING) };
}
