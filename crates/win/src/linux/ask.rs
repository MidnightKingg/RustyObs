//! Asks the user for a folder or a file, with the dialog of their desktop.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::{env, fs, thread};

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

use super::{net, portal};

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

/// The answer comes when the user has chosen, or not at all. `owner` is a window of RustyObs.
pub fn ask(owner: isize, what: What) -> Receiver<Vec<PathBuf>> {
    let (chosen, answer) = channel();
    thread::spawn(move || match choose(owner, &what) {
        Ok(Some(paths)) => _ = chosen.send(paths),
        Ok(None) => {}
        Err(e) => tell(&format!("Your desktop shows no dialog for files. It needs xdg-desktop-portal, and the part of it for your desktop. ({e})")),
    });
    answer
}

fn choose(owner: isize, what: &What) -> zbus::Result<Option<Vec<PathBuf>>> {
    let to = Connection::session()?;
    let part = portal::part(&to, "FileChooser")?;
    let (mut wishes, mut call, mut title) = (HashMap::new(), "OpenFile", "Open");
    // Of a kind: every ending, whether in small letters or not.
    let kinds = |name: &str, endings: &str| Value::from(vec![(name.to_owned(), endings.split(';').map(|e| (0u32, any_case(e))).collect::<Vec<_>>())]);
    match what {
        What::Folder => {
            wishes.insert("directory", true.into());
            title = "Select a Folder";
        }
        What::File(name, endings) => _ = wishes.insert("filters", kinds(name, endings)),
        What::Files(name, endings) => {
            wishes.insert("filters", kinds(name, endings));
            wishes.insert("multiple", true.into());
        }
        What::Save(name, ending, file) => {
            wishes.insert("filters", kinds(name, &format!("*.{ending}")));
            wishes.insert("current_name", format!("{file}.{ending}").into());
            (call, title) = ("SaveFile", "Save");
        }
    }
    let window = portal::parent(owner);
    let Some(answer) = portal::ask(&to, &part, call, wishes, |wishes| (window, title, wishes))? else { return Ok(None) };
    let all: Vec<String> = answer.get("uris").and_then(|v: &OwnedValue| v.try_clone().ok()?.try_into().ok()).unwrap_or_default();
    let mut paths: Vec<PathBuf> = all.iter().filter_map(|uri| path(uri)).collect();
    if let (What::Save(_, ending, _), Some(path)) = (what, paths.first_mut()) && path.extension().is_none() {
        path.set_extension(ending);
    }
    Ok((!paths.is_empty()).then_some(paths))
}

/// `*.png` as `*.[pP][nN][gG]`.
fn any_case(ending: &str) -> String {
    ending.chars().map(|c| if c.is_ascii_alphabetic() { format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()) } else { c.to_string() }).collect()
}

/// The file that `file:///a%20b` is.
fn path(uri: &str) -> Option<PathBuf> {
    let mut rest = uri.strip_prefix("file://")?.bytes();
    let mut out = Vec::new();
    while let Some(byte) = rest.next() {
        let digit = |b: Option<u8>| char::from(b?).to_digit(16);
        out.push(if byte == b'%' { (digit(rest.next())? * 16 + digit(rest.next())?) as u8 } else { byte });
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out))).filter(|p| p.is_absolute())
}

/// Opens a folder in the file manager.
pub fn open_folder(folder: &Path) {
    // Only if it is one: anything else would be started.
    if folder.is_dir() {
        net::show(folder);
    }
}

fn user() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Where the desktop keeps a user's films, or nothing.
pub fn videos() -> Option<PathBuf> {
    let user = user()?;
    let settings = env::var_os("XDG_CONFIG_HOME").map_or_else(|| user.join(".config"), PathBuf::from);
    let said = fs::read_to_string(settings.join("user-dirs.dirs")).unwrap_or_default();
    Some(videos_in(&said, &user).unwrap_or_else(|| user.join("Videos")))
}

/// <https://www.freedesktop.org/wiki/Software/xdg-user-dirs/>
fn videos_in(said: &str, user: &Path) -> Option<PathBuf> {
    let place = said.lines().find_map(|l| l.trim().strip_prefix("XDG_VIDEOS_DIR="))?.trim_matches('"');
    match place.strip_prefix("$HOME") {
        Some(rest) => Some(user.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(place)).filter(|p| p.is_absolute()),
    }
}

/// How much room there is where `folder` is, in bytes.
pub fn room(folder: &Path) -> Option<u64> {
    let folder = CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut about: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(folder.as_ptr(), &mut about) } == 0).then(|| about.f_bavail as u64 * about.f_frsize as u64)
}

/// Says something before there is a window to say it in.
pub fn tell(text: &str) {
    eprintln!("RustyObs: {text}");
    let show = || -> zbus::Result<()> {
        let to = Connection::session()?;
        let hints: HashMap<&str, Value<'_>> = HashMap::from([("urgency", 2u8.into())]);
        let all = ("RustyObs", 0u32, "rustyobs", "RustyObs", text, Vec::<&str>::new(), hints, 0i32);
        to.call_method(Some("org.freedesktop.Notifications"), "/org/freedesktop/Notifications", Some("org.freedesktop.Notifications"), "Notify", &all).map(|_| ())
    };
    _ = show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_kinds_are_read_as_the_desktop_writes_them() {
        assert_eq!(path("file:///home/a%20b/%C3%B6.png"), Some(PathBuf::from("/home/a b/ö.png")));
        assert!(path("https://a.b/c").is_none() && path("file://host/c%2").is_none() && path("file://a").is_none());
        assert_eq!(any_case("*.mp4"), "*.[mM][pP]4");
        let user = Path::new("/home/a");
        assert_eq!(videos_in("# x\nXDG_MUSIC_DIR=\"$HOME/M\"\nXDG_VIDEOS_DIR=\"$HOME/My Films\"\n", user), Some("/home/a/My Films".into()));
        assert_eq!(videos_in("XDG_VIDEOS_DIR=\"/data/v\"", user), Some("/data/v".into()));
        assert_eq!((videos_in("", user), videos_in("XDG_VIDEOS_DIR=\"v\"", user)), (None, None));
        assert!(room(Path::new("/")).unwrap() > 0 && room(Path::new("/no such folder")).is_none());
    }
}
