//! What a setup needs of Windows: where programs of one user go, and shortcuts to them.

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile};
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_RoamingAppData, FOLDERID_UserProgramFiles, IShellLinkW, KF_FLAG_CREATE, SHGetKnownFolderPath, ShellLink};
use windows::core::{GUID, HSTRING, Interface, Result};

/// The entry of Umbercast among the programs of this user, in the registry.
pub const ENTRY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Umbercast";

fn known(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_CREATE, None)?;
        let out = PathBuf::from(path.to_hstring().to_os_string());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(out)
    }
}

/// Where programs go that one user installs for themself.
pub fn programs() -> Result<PathBuf> {
    known(&FOLDERID_UserProgramFiles)
}

/// The user's start menu.
pub fn menu() -> Result<PathBuf> {
    known(&FOLDERID_Programs)
}

pub fn desktop() -> Result<PathBuf> {
    known(&FOLDERID_Desktop)
}

/// Where programs keep their settings.
pub fn settings() -> Result<PathBuf> {
    known(&FOLDERID_RoamingAppData)
}

/// Makes a shortcut at `at` that starts `program`.
pub fn shortcut(at: &Path, program: &Path, about: &str) -> Result<()> {
    crate::com();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(program))?;
        link.SetDescription(&HSTRING::from(about))?;
        if let Some(folder) = program.parent() {
            link.SetWorkingDirectory(&HSTRING::from(folder))?;
        }
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

/// From here on parts of a program are only taken from Windows. A setup is started where downloads are, and
/// whatever else was downloaded there should not become a part of it.
pub fn only_windows_parts() {
    _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}
