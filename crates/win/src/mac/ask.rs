//! Asks the user for a folder or a file, with the dialog of macOS.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel, NSSavePanel};
use objc2_core_foundation::{CFString, CFUserNotificationDisplayNotice, kCFUserNotificationStopAlertLevel};
use objc2_foundation::{NSArray, NSString};

use super::net;
pub use crate::open::room;

/// What is asked for.
pub enum What {
    Folder,
    /// One file. Its kind has a name, and these endings: `*.png;*.jpg`.
    File(&'static str, &'static str),
    /// Any number of them.
    Files(&'static str, &'static str),
    /// Where to write a file: its kind, its ending, and what it is called at first.
    Save(&'static str, &'static str, String),
}

/// The answer comes when the user has chosen, or not at all.
pub fn ask(_: isize, what: What) -> Receiver<Vec<PathBuf>> {
    let (chosen, answer) = channel();
    let Some(here) = MainThreadMarker::new() else { return answer };
    let open = NSOpenPanel::openPanel(here);
    open.setCanChooseFiles(!matches!(what, What::Folder));
    open.setCanChooseDirectories(matches!(what, What::Folder));
    open.setAllowsMultipleSelection(matches!(what, What::Files(..)));
    let panel: Retained<NSSavePanel> = if let What::Save(.., name) = &what {
        let save = NSSavePanel::savePanel(here);
        save.setNameFieldStringValue(&NSString::from_str(name));
        save
    } else {
        open.setCanCreateDirectories(true);
        Retained::into_super(open.clone())
    };
    let endings = match &what {
        What::Folder => Vec::new(),
        What::File(_, endings) | What::Files(_, endings) => kinds(endings),
        What::Save(_, ending, _) => vec![*ending],
    };
    if !endings.is_empty() {
        let endings: Vec<_> = endings.into_iter().map(NSString::from_str).collect();
        // What came after it wants to know what each kind is called for macOS, of which there are some that it does not know.
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&endings)));
    }
    let done = panel.clone();
    let done = RcBlock::new(move |answer: NSModalResponse| {
        if answer == NSModalResponseOK {
            let urls = done.downcast_ref::<NSOpenPanel>().map_or_else(|| done.URL().into_iter().collect(), |open| open.URLs().to_vec());
            _ = chosen.send(urls.iter().filter_map(|u| Some(PathBuf::from(u.path()?.to_string()))).collect());
        }
    });
    panel.beginWithCompletionHandler(&done);
    answer
}

/// `*.png;*.jpg` as `png` and `jpg`. Nothing if any file will do.
fn kinds(endings: &'static str) -> Vec<&'static str> {
    endings.split(';').map(|e| e.strip_prefix("*.").filter(|e| *e != "*")).collect::<Option<_>>().unwrap_or_default()
}

/// Opens a folder in the Finder.
pub fn open_folder(folder: &Path) {
    // Only if it is one, and not an app, which is one for the Finder and would be started.
    if folder.is_dir() && folder.extension().is_none_or(|e| !e.eq_ignore_ascii_case("app")) {
        net::show(folder);
    }
}

/// Where a user's films are, or nothing.
pub fn videos() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|home| home.join("Movies"))
}

/// Says something before there is a window to say it in.
pub fn tell(text: &str) {
    eprintln!("RustyObs: {text}");
    // Tests have nobody who would close it.
    if !cfg!(test) {
        CFUserNotificationDisplayNotice(0.0, kCFUserNotificationStopAlertLevel, None, None, None, Some(&CFString::from_static_str("RustyObs")), Some(&CFString::from_str(text)), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_read_as_windows_writes_them() {
        assert_eq!((kinds("*.png;*.JPG"), kinds("*.*"), kinds("ffmpeg")), (vec!["png", "JPG"], vec![], vec![]));
    }
}
