//! What a Wayland desktop lets others capture: it asks the user which display or window, and gives its pictures through
//! PipeWire. <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html>

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::cell::RefCell;
use std::error::Error;
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::sync::atomic::Ordering;
use std::{env, thread};

use pipewire as pw;
use pw::spa;
use pw::spa::buffer::meta::MetaVideoCrop;
use pw::spa::param::ParamType;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::{Object, Pod, Value as PodValue, object, property};
use pw::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
use umbercast_core::project::Size;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use super::capture::Shared;
use super::portal::{self, Wishes};
use crate::gpu::Gpu;

/// Captures until it is dropped.
pub struct Cast {
    gpu: Gpu,
    display: Option<String>,
    cursor: bool,
    quit: pw::channel::Sender<()>,
}

impl Drop for Cast {
    fn drop(&mut self) {
        _ = self.quit.send(());
    }
}

impl Cast {
    /// `display`: its name; without one, the user chooses a window. Its pictures come once they have. If they do not want
    /// to, none come, and they are not asked again until this is opened anew.
    /// `again`: they are asked even if they have allowed this display before, as that can have been the wrong one.
    pub fn start(gpu: &Gpu, display: Option<String>, cursor: bool, again: bool, shared: Arc<Shared>) -> Self {
        let (quit, over) = pw::channel::channel();
        let this = Self { gpu: gpu.clone(), display: display.clone(), cursor, quit: quit.clone() };
        let gpu = gpu.clone();
        shared.without("Your desktop asks you what Umbercast may show.");
        thread::spawn(move || {
            let all = || -> Result<(), Box<dyn Error>> {
                // The connection stays: the capture ends with it.
                let to = Connection::session()?;
                let Some((session, node, remote)) = choose(&to, display.as_deref(), cursor, again)? else { return Ok(()) };
                let mut closed = Proxy::new(&to, portal::SERVICE, session, "org.freedesktop.portal.Session")?.receive_signal("Closed")?;
                // The user has ended it in their desktop, or this is over and the connection with it.
                thread::spawn(move || closed.next().map(|_| quit.send(())));
                let mut shown = Ok(());
                if !shared.stop.load(Ordering::Relaxed) {
                    shared.without("Your desktop has not sent a picture yet.");
                    shown = show(&gpu, node, remote, &shared, over);
                }
                to.close()?;
                shown
            };
            match all() {
                Ok(()) => shared.without("Your desktop does not show this, as it was not allowed or has been ended. Choose Again in the properties asks you once more."),
                Err(e) => shared.without(&format!("Your desktop does not let Umbercast capture it. It needs xdg-desktop-portal with the part of it for your desktop, and PipeWire. ({e})")),
            }
        });
        this
    }

    /// The same, but the user is asked what it is.
    pub fn again(&self, shared: Arc<Shared>) -> Self {
        Self::start(&self.gpu, self.display.clone(), self.cursor, true, shared)
    }
}

type Answer = std::collections::HashMap<String, OwnedValue>;

fn text(answer: &Answer, name: &str) -> Option<String> {
    answer.get(name).and_then(|v| v.downcast_ref::<String>().ok())
}

/// Which stream the desktop gives, and where. Nothing if the user does not want it.
fn choose(to: &Connection, display: Option<&str>, cursor: bool, again: bool) -> zbus::Result<Option<(ObjectPath<'static>, u32, OwnedFd)>> {
    let part = portal::part(to, "ScreenCast")?;
    let mut wishes = Wishes::new();
    portal::session(&mut wishes);
    let Some(made) = portal::ask(to, &part, "CreateSession", wishes, |w| (w,))? else { return Ok(None) };
    let session = text(&made, "session_handle").ok_or_else(|| zbus::Error::Failure("no session".into()))?;
    let session = ObjectPath::try_from(session)?;
    // The pointer in the picture, or not at all.
    let with_cursor = cursor && part.get_property::<u32>("AvailableCursorModes").is_ok_and(|modes| modes & 2 != 0);
    let kind: u32 = if display.is_some() { 1 } else { 2 };
    let mut wishes = Wishes::from([("types", kind.into()), ("multiple", false.into()), ("cursor_mode", (if with_cursor { 2u32 } else { 1 }).into())]);
    // What was allowed once has a name, by which it is allowed the next time without asking, until the user takes it back.
    // Not a window: which one it is can only be said by choosing it.
    let list = display.zip(list());
    if let Some((display, list)) = &list {
        wishes.insert("persist_mode", 2u32.into());
        if let Some(known) = allowed(list, display).filter(|_| !again) {
            wishes.insert("restore_token", known.into());
        }
    }
    if portal::ask(to, &part, "SelectSources", wishes, |w| (&session, w))?.is_none() {
        return Ok(None);
    }
    let started = portal::ask(to, &part, "Start", Wishes::new(), |w| (&session, "", w))?;
    // Each name is good for once.
    if let Some((display, list)) = &list {
        _ = allow(list, display, started.as_ref().and_then(|s| text(s, "restore_token")).as_deref());
    }
    let Some(started) = started else { return Ok(None) };
    let stream = || {
        let Value::Array(all) = &**started.get("streams")? else { return None };
        let Value::Structure(first) = all.first()? else { return None };
        first.fields().first()?.downcast_ref::<u32>().ok()
    };
    let Some(node) = stream() else { return Ok(None) };
    let remote: zbus::zvariant::OwnedFd = part.call("OpenPipeWireRemote", &(&session, Wishes::new()))?;
    Ok(Some((session.into_owned(), node, remote.into())))
}

/// Where the names are kept under which the user has allowed something.
fn list() -> Option<PathBuf> {
    let state = env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    Some(state.or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/state")))?.join("Umbercast").join("allowed-captures"))
}

fn allowed(list: &Path, key: &str) -> Option<String> {
    fs::read_to_string(list).ok()?.lines().find_map(|line| Some(line.strip_prefix(key)?.strip_prefix('\t')?.to_owned()))
}

fn allow(list: &Path, key: &str, name: Option<&str>) -> std::io::Result<()> {
    // Two captures can be allowed at the same time.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock();
    let before = fs::read_to_string(list).unwrap_or_default();
    let others = before.lines().filter(|line| line.split('\t').next() != Some(key)).map(str::to_owned);
    let all: String = others.chain(name.map(|n| format!("{key}\t{n}"))).map(|line| line + "\n").collect();
    fs::create_dir_all(list.parent().unwrap_or(list))?;
    // Only for this user.
    OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(list)?.write_all(all.as_bytes())
}

fn bytes(object: Object) -> Vec<u8> {
    let made = spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &PodValue::Object(object));
    made.map(|(to, _)| to.into_inner()).unwrap_or_default()
}

/// Takes pictures until it is `over`.
fn show(gpu: &Gpu, node: u32, remote: OwnedFd, shared: &Arc<Shared>, over: pw::channel::Receiver<()>) -> Result<(), Box<dyn Error>> {
    pw::init();
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_fd_rc(remote, None)?;
    let stream = pw::stream::StreamBox::new(&core, "Umbercast", pw::properties::properties! { *pw::keys::MEDIA_TYPE => "Video", *pw::keys::MEDIA_CATEGORY => "Capture", *pw::keys::MEDIA_ROLE => "Screen" })?;
    let (ends, breaks) = (main.clone(), main.clone());
    let trouble = Rc::<RefCell<Option<String>>>::default();
    let why = trouble.clone();
    let _over = over.attach(main.loop_(), move |()| ends.quit());
    let (gpu, shared) = (gpu.clone(), shared.clone());
    let mut tight = Vec::new();
    let _listens = stream
        .add_local_listener_with_user_data(VideoInfoRaw::default())
        .state_changed(move |_, _, _, now| {
            let what = match now {
                pw::stream::StreamState::Error(what) => what,
                pw::stream::StreamState::Unconnected => "PipeWire has ended".into(),
                _ => return,
            };
            *why.borrow_mut() = Some(what);
            breaks.quit();
        })
        .param_changed(|stream, format, id, param| {
            if let Some(param) = param.filter(|_| id == ParamType::Format.as_raw()) && format.parse(param).is_ok() {
                // Some give a large picture, and say which part of it is the window.
                let crop = bytes(object! {
                    SpaTypes::ObjectParamMeta,
                    ParamType::Meta,
                    spa::pod::Property::new(spa::sys::SPA_PARAM_META_type, PodValue::Id(spa::utils::Id(spa::sys::SPA_META_VideoCrop))),
                    spa::pod::Property::new(spa::sys::SPA_PARAM_META_size, PodValue::Int(size_of::<spa::sys::spa_meta_region>() as i32)),
                });
                _ = stream.update_params(&mut [Pod::from_bytes(&crop)].into_iter().flatten().collect::<Vec<_>>());
            }
        })
        .process(move |stream, format| {
            // Only the latest counts. The others are given back.
            let Some(mut buffer) = std::iter::from_fn(|| stream.dequeue_buffer()).last() else { return };
            let whole = (format.size().width, format.size().height);
            let part = buffer.find_meta::<MetaVideoCrop>().map(|c| c.meta_region().as_raw().region).filter(|r| r.size.width > 0 && r.size.height > 0);
            let part = part.map_or(([0, 0], whole), |r| ([r.position.x.max(0) as u32, r.position.y.max(0) as u32], (r.size.width, r.size.height)));
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let (from, pitch, long) = (data.chunk().offset() as usize, data.chunk().stride(), data.chunk().size());
            let Some(pixels) = data.data().and_then(|d| d.get(from..)).filter(|_| long > 0 && pitch > 0) else { return };
            let red_first = matches!(format.format(), VideoFormat::RGBx | VideoFormat::RGBA);
            if cut(pixels, pitch as usize, whole, part, red_first, &mut tight) {
                _ = shared.keep(&gpu, part.1, &tight);
            }
        })
        .register()?;
    let wanted = bytes(object! {
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        property!(FormatProperties::MediaType, Id, MediaType::Video),
        property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        property!(FormatProperties::VideoFormat, Choice, Enum, Id, VideoFormat::BGRx, VideoFormat::BGRx, VideoFormat::BGRA, VideoFormat::RGBx, VideoFormat::RGBA),
        property!(FormatProperties::VideoSize, Choice, Range, Rectangle, Rectangle { width: 1920, height: 1080 }, Rectangle { width: 1, height: 1 }, Rectangle { width: 16384, height: 16384 }),
        property!(FormatProperties::VideoFramerate, Choice, Range, Fraction, Fraction { num: 60, denom: 1 }, Fraction { num: 0, denom: 1 }, Fraction { num: 1000, denom: 1 }),
    });
    let mut wanted: Vec<&Pod> = Pod::from_bytes(&wanted).into_iter().collect();
    stream.connect(Direction::Input, Some(node), pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS, &mut wanted)?;
    main.run();
    trouble.take().map_or(Ok(()), |what| Err(what.into()))
}

/// Copies a part of a picture without the gaps between its rows, blue first. False if it is not all there.
fn cut(from: &[u8], pitch: usize, whole: Size, part: ([u32; 2], Size), red_first: bool, to: &mut Vec<u8>) -> bool {
    let ([x, y], (wide, high)) = part;
    let (left, row) = (x as usize * 4, wide as usize * 4);
    let fits = x + wide <= whole.0 && y + high <= whole.1 && left + row <= pitch && (y + high).checked_sub(1).is_some_and(|last| last as usize * pitch + left + row <= from.len());
    if fits {
        to.clear();
        for line in from.chunks(pitch).skip(y as usize).take(high as usize) {
            to.extend(&line[left..left + row]);
        }
        if red_first {
            to.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
        }
    }
    fits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_a_picture_is_taken_only_if_it_is_there() {
        // 3 x 2, with four bytes more in each row.
        let from: Vec<u8> = (0..32).collect();
        let mut to = Vec::new();
        assert!(cut(&from, 16, (3, 2), ([1, 1], (2, 1)), true, &mut to));
        assert_eq!(to, [22, 21, 20, 23, 26, 25, 24, 27]);
        // Without the gap after the last row.
        assert!(cut(&from[..28], 16, (3, 2), ([0, 0], (3, 2)), false, &mut to));
        assert_eq!((to.len(), to[12]), (24, 16));
        for (long, part) in [(27, ([0, 0], (3, 2))), (32, ([2, 0], (2, 1))), (32, ([0, 1], (1, 2))), (32, ([0, 0], (0, 0)))] {
            assert!(!cut(&from[..long], 16, (3, 2), part, false, &mut to), "{part:?}");
        }
    }

    #[test]
    fn what_was_allowed_is_known_until_it_is_not() {
        let list = env::temp_dir().join(format!("umbercast-win-{}-allowed", std::process::id())).join("list");
        assert_eq!(allowed(&list, "DP-1"), None);
        allow(&list, "DP-1", Some("one")).unwrap();
        allow(&list, "DP-10", Some("ten")).unwrap();
        allow(&list, "DP-1", Some("two")).unwrap();
        assert_eq!((allowed(&list, "DP-1").as_deref(), allowed(&list, "DP-10").as_deref()), (Some("two"), Some("ten")));
        allow(&list, "DP-1", None).unwrap();
        assert_eq!((allowed(&list, "DP-1"), allowed(&list, "DP-10").as_deref()), (None, Some("ten")));
        fs::remove_dir_all(list.parent().unwrap()).unwrap();
    }
}
