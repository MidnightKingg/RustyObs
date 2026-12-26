//! Web pages, with WebKitGTK: the engine of GNOME Web, which most desktops have. It runs in a process of its own, which is
//! this program once more: if a page brings it down, the stream goes on, and the stream keys are not in its memory.
//!
//! A page shows and plays. It gets no camera, microphone or place, saves no file, and opens no window and no program.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use umbercast_core::project::Size;

use crate::gpu::{Gpu, Picture};
use crate::pool::Pool;
pub use crate::site::{At, Place, Seen, Site, Touch, is_open_to_others};
pub use crate::webkit::help;
use crate::{Result, say, secret};

/// How long until a page that did not load is tried again, and one that crashed: what crashes each time must
/// not keep the computer busy.
const AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const SOON: Duration = Duration::from_secs(1);
const CRASHED: &str = "The page stopped working.";
/// What pages keep to know the user by, sealed: whoever has it is logged in as them.
const COOKIES: &str = "cookies.sealed";

/// What this program is begun with to be the engine: it then calls `help`. Tests are other programs.
pub static HELPER: Mutex<&[&str]> = Mutex::new(if cfg!(test) { &["page::tests::pages_helper", "--exact", "--ignored", "--nocapture"] } else { &["--pages"] });

/// What the engine is told: a line for each. The first is a `Begin`.
#[derive(Serialize, Deserialize)]
pub(crate) struct Begin {
    pub folder: PathBuf,
    pub cookies: Vec<Cookie>,
}

#[derive(Serialize, Deserialize)]
pub(crate) enum Ask {
    Open(u64, Opening),
    Seen(u64, bool),
    Place(u64, Place),
    /// And whether nothing of it is taken from what is kept.
    Reload(u64, bool),
    Touch(u64, Touch),
    /// The picture was taken, so that the next one can go in its place.
    Taken(u64),
    Close(u64),
    /// Ends the process of a page, for tests.
    Crash(u64),
}

/// Each time a page is opened it has another number: what is told of the one before is then for nobody.
#[derive(Serialize, Deserialize)]
pub(crate) struct Opening {
    pub address: String,
    /// The file, if it is one of the user's.
    pub file: Option<PathBuf>,
    pub size: Size,
    pub fps: u32,
    pub css: String,
    pub mute: bool,
    pub seen: bool,
    /// Inside this window, and not as a picture.
    pub window: Option<u32>,
}

/// What it answers.
#[derive(Serialize, Deserialize)]
pub(crate) enum Tell {
    /// There is no engine, and why.
    None(String),
    /// Where its pictures will be: a file of that process, by its number.
    Room(u64, i32),
    Loaded(u64),
    Picture(u64),
    Failed(u64, String),
    Crashed(u64),
    /// The user clicked on something that wants a window of its own.
    Link(String),
    Cookies(Vec<Cookie>),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    /// In seconds since 1970.
    pub expires: i64,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: i32,
}

#[derive(Default)]
struct Face {
    picture: Option<Picture>,
    trouble: Option<String>,
}

enum To {
    Pictures(Gpu),
    /// Inside this one.
    Window(u32),
}

enum Order {
    Open(u64, Box<Site>, To, Arc<Mutex<Face>>),
    Seen(u64, Seen),
    Place(u64, Place),
    Refresh(u64),
    Touch(u64, Touch),
    Close(u64),
    /// From the engine that was begun as this one; nothing once it has ended.
    Heard(u64, Option<Tell>),
    /// For tests: only a page, or all of the engine.
    #[cfg(test)]
    Crash(u64, bool),
    /// For tests: what has the cookies in memory ends.
    #[cfg(test)]
    Forget,
    End,
}

/// The engine, which begins with the first page and ends with the last.
#[derive(Clone)]
pub struct Pages(Arc<Desk>);

struct Desk(Mutex<(Sender<Order>, u64)>);

impl Pages {
    /// What pages keep, as cookies, goes into `folder`.
    pub fn start(folder: PathBuf) -> Self {
        let (orders, mine) = channel();
        let heard = orders.clone();
        thread::spawn(move || Engine { folder, heard, helper: None, count: 0, cookies: None, pages: HashMap::new() }.run(&mine));
        Self(Arc::new(Desk(Mutex::new((orders, 0)))))
    }

    /// Opens a page that is only a picture.
    pub fn open(&self, gpu: &Gpu, site: Site) -> Page {
        self.make(site, To::Pictures(gpu.clone()))
    }

    /// Opens one in a window. It is not seen before it has a place.
    pub fn dock(&self, window: isize, site: Site) -> Page {
        let page = self.make(site, To::Window(window as u32));
        page.seen(Seen { shown: true, on_air: false, looked: true });
        page
    }

    fn make(&self, site: Site, to: To) -> Page {
        let id = {
            let mut orders = self.0.0.lock().unwrap();
            orders.1 += 1;
            orders.1
        };
        let face: Arc<Mutex<Face>> = Arc::default();
        self.order(Order::Open(id, Box::new(site), to, face.clone()));
        Page { pages: self.clone(), id, face, was: Mutex::default() }
    }

    fn order(&self, order: Order) {
        _ = self.0.0.lock().unwrap().0.send(order);
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        _ = self.0.get_mut().unwrap().0.send(Order::End);
    }
}

/// A page, open until this is dropped.
pub struct Page {
    pages: Pages,
    id: u64,
    face: Arc<Mutex<Face>>,
    was: Mutex<(Seen, Option<Place>)>,
}

impl Page {
    pub fn picture(&self) -> Option<Picture> {
        self.face.lock().unwrap().picture.clone()
    }

    pub fn trouble(&self) -> Option<String> {
        self.face.lock().unwrap().trouble.clone()
    }

    pub fn seen(&self, seen: Seen) {
        if std::mem::replace(&mut self.was.lock().unwrap().0, seen) != seen {
            self.pages.order(Order::Seen(self.id, seen));
        }
    }

    pub fn place(&self, place: &Place) {
        let was = &mut self.was.lock().unwrap().1;
        if was.as_ref() != Some(place) {
            *was = Some(place.clone());
            self.pages.order(Order::Place(self.id, place.clone()));
        }
    }

    /// Loads it again, and nothing of it from what is kept.
    pub fn refresh(&self) {
        self.pages.order(Order::Refresh(self.id));
    }

    pub fn touch(&self, touch: Touch) {
        self.pages.order(Order::Touch(self.id, touch));
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.pages.order(Order::Close(self.id));
    }
}

/// The process of the engine.
struct Helper {
    process: Child,
    socket: UnixStream,
    /// Which one it is, of all that were begun.
    number: u64,
}

impl Drop for Helper {
    fn drop(&mut self) {
        // Those it has begun itself end with it.
        _ = self.process.kill();
        _ = self.process.wait();
    }
}

impl Helper {
    fn start(number: u64, begin: &Begin, heard: Sender<Order>) -> Result<Self> {
        let (socket, other) = UnixStream::pair()?;
        let mut order = Command::new("/proc/self/exe");
        order.args(*HELPER.lock().unwrap()).stdin(Stdio::from(OwnedFd::from(other)));
        if !cfg!(test) {
            // The engine could say an address there.
            order.stdout(Stdio::null()).stderr(Stdio::null());
        }
        // The main window is one of X11 too. A pixel of a page is one of the picture, whatever the displays are set to.
        // The last one gives the pictures as they are, without a way through the graphics card.
        order.envs([("GDK_BACKEND", "x11"), ("GDK_SCALE", "1"), ("GDK_DPI_SCALE", "1"), ("NO_AT_BRIDGE", "1"), ("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1")]);
        let (process, answers) = (order.spawn()?, BufReader::new(socket.try_clone()?));
        thread::spawn(move || {
            for told in answers.lines().map_while(|line| line.ok()).filter_map(|line| serde_json::from_str(&line).ok()) {
                _ = heard.send(Order::Heard(number, Some(told)));
            }
            _ = heard.send(Order::Heard(number, None));
        });
        let mut this = Self { process, socket, number };
        this.tell(begin);
        Ok(this)
    }

    /// If it is not there any more, its thread says so.
    fn tell(&mut self, what: &impl Serialize) {
        let mut line = serde_json::to_vec(what).unwrap_or_default();
        line.push(b'\n');
        _ = self.socket.write_all(&line);
    }
}

struct Engine {
    folder: PathBuf,
    heard: Sender<Order>,
    helper: Option<Helper>,
    /// How many helpers were begun, and how often a page was opened.
    count: u64,
    /// As they were last kept. Nothing if they could not be read, and may not be lost.
    cookies: Option<Vec<Cookie>>,
    pages: HashMap<u64, Open>,
}

struct Open {
    site: Site,
    to: To,
    place: Place,
    face: Arc<Mutex<Face>>,
    seen: Seen,
    state: State,
    pool: Pool,
}

enum State {
    /// Not open; not before then.
    Shut(Option<Instant>),
    There(View),
}

struct View {
    number: u64,
    /// Where its pictures are, and the last of them.
    room: Option<File>,
    bytes: Vec<u8>,
    /// Something of it can be seen.
    there: bool,
}

impl Engine {
    fn run(mut self, orders: &Receiver<Order>) {
        loop {
            let next = self.step(Instant::now());
            let order = match next {
                None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(next) => orders.recv_timeout(next.saturating_duration_since(Instant::now())),
            };
            match order {
                Ok(Order::End) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(order) => self.obey(order),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn tell(&mut self, what: &Ask) {
        _ = self.helper.as_mut().map(|helper| helper.tell(what));
    }

    /// The number of a page that is open.
    fn number(&self, id: u64) -> Option<u64> {
        self.pages.get(&id).and_then(|page| if let State::There(view) = &page.state { Some(view.number) } else { None })
    }

    /// Closes it, if it is open. It is not opened again before then.
    fn shut(&mut self, id: u64, until: Option<Instant>) {
        let number = self.number(id);
        self.pages.get_mut(&id).into_iter().for_each(|page| page.state = State::Shut(until));
        number.into_iter().for_each(|number| self.tell(&Ask::Close(number)));
    }

    fn obey(&mut self, order: Order) {
        match order {
            Order::Open(id, site, to, face) => {
                let page = Open { site: *site, to, place: Place::default(), face, seen: Seen::default(), state: State::Shut(None), pool: Pool::default() };
                self.pages.insert(id, page);
            }
            Order::Close(id) => {
                self.shut(id, None);
                self.pages.remove(&id);
            }
            Order::Seen(id, seen) => {
                let Some(page) = self.pages.get_mut(&id) else { return };
                let was = std::mem::replace(&mut page.seen, seen);
                if !page.is_wanted() {
                    page.face.lock().unwrap().picture = None;
                    return self.shut(id, None);
                }
                let again = page.site.refresh && seen.on_air && !was.on_air;
                let Some(number) = self.number(id) else { return };
                self.tell(&Ask::Seen(number, seen.shown && seen.looked));
                if again {
                    self.tell(&Ask::Reload(number, false));
                }
            }
            Order::Place(id, place) => {
                self.pages.get_mut(&id).into_iter().for_each(|page| page.place = place.clone());
                self.number(id).into_iter().for_each(|number| self.tell(&Ask::Place(number, place.clone())));
            }
            Order::Refresh(id) => {
                // One that waits to be tried again is tried now.
                let Some(number) = self.number(id) else { return self.shut(id, None) };
                // A file that is gone is found out when it is opened.
                let there = self.pages.get(&id).is_some_and(|page| address(&page.site.at).is_ok());
                if there { self.tell(&Ask::Reload(number, true)) } else { self.shut(id, None) }
            }
            Order::Touch(id, touch) => self.number(id).into_iter().for_each(|number| self.tell(&Ask::Touch(number, touch.clone()))),
            Order::Heard(helper, told) => {
                if self.helper.as_ref().is_some_and(|h| h.number == helper) {
                    self.hear(told);
                }
            }
            #[cfg(test)]
            Order::Crash(id, all) => {
                let number = self.number(id).unwrap();
                if all { _ = self.helper.as_mut().unwrap().process.kill() } else { self.tell(&Ask::Crash(number)) }
            }
            #[cfg(test)]
            Order::Forget => {
                let helper = self.helper.as_ref().unwrap().process.id().to_string();
                assert!(Command::new("pkill").args(["-KILL", "-P", &helper, "WebKitNetwork"]).status().unwrap().success());
            }
            Order::End => {}
        }
    }

    fn hear(&mut self, told: Option<Tell>) {
        let now = Instant::now();
        let (number, told) = match told {
            Some(Tell::Room(n, _) | Tell::Loaded(n) | Tell::Picture(n) | Tell::Failed(n, _) | Tell::Crashed(n)) => (n, told.unwrap()),
            Some(Tell::None(why)) => return self.lose(&why, now + AGAIN),
            None => return self.lose(CRASHED, now + SOON),
            Some(Tell::Link(address)) => return open_address(&address),
            Some(Tell::Cookies(cookies)) => return self.keep(cookies),
        };
        // It may have been closed in the meantime.
        let Some((id, page)) = self.pages.iter_mut().find(|(_, page)| matches!(&page.state, State::There(view) if view.number == number)) else { return };
        let id = *id;
        let State::There(view) = &mut page.state else { return };
        match told {
            Tell::Room(_, file) => {
                let process = self.helper.as_ref().map_or(0, |h| h.process.id());
                view.room = File::open(format!("/proc/{process}/fd/{file}")).ok();
            }
            Tell::Loaded(_) => {
                view.there = true;
                page.face.lock().unwrap().trouble = None;
            }
            Tell::Picture(_) => {
                if let Some(picture) = page.take() {
                    page.face.lock().unwrap().picture = Some(picture);
                }
                self.tell(&Ask::Taken(number));
            }
            Tell::Failed(_, why) => {
                page.fails(why);
                self.shut(id, Some(now + AGAIN));
            }
            Tell::Crashed(_) => {
                page.fails(CRASHED.into());
                self.shut(id, Some(now + SOON));
            }
            _ => {}
        }
    }

    /// The engine is gone, and all pages with it.
    fn lose(&mut self, why: &str, until: Instant) {
        self.helper = None;
        for page in self.pages.values_mut().filter(|page| matches!(page.state, State::There(_))) {
            page.fails(why.into());
            page.state = State::Shut(Some(until));
        }
    }

    /// Opens what is wanted. Says when there is more to do.
    fn step(&mut self, now: Instant) -> Option<Instant> {
        let due: Vec<u64> = self.pages.iter().filter(|(_, page)| page.is_wanted() && matches!(page.state, State::Shut(until) if until.is_none_or(|until| until <= now))).map(|(id, _)| *id).collect();
        for id in due {
            let found = address(&self.pages[&id].site.at);
            // Such as a file that is not there: the engine is not needed to find out.
            let begun = found.and_then(|address| self.begin().map(|()| address).map_err(|e| say(&e)));
            self.count += 1;
            let (number, Some(page)) = (self.count, self.pages.get_mut(&id)) else { continue };
            match begun {
                Ok(address) => {
                    page.state = State::There(View { number, room: None, bytes: Vec::new(), there: false });
                    let (opening, place) = (page.opening(address), page.place.clone());
                    self.tell(&Ask::Open(number, opening));
                    self.tell(&Ask::Place(number, place));
                }
                Err(why) => {
                    page.fails(why);
                    page.state = State::Shut(Some(now + AGAIN));
                }
            }
        }
        if self.pages.values().all(|page| matches!(page.state, State::Shut(_)) && !page.is_wanted()) {
            // Its processes end, and what is only for this time is forgotten. Not when a page waits to be tried again.
            self.helper = None;
        }
        self.pages.values().filter(|page| page.is_wanted()).filter_map(|page| if let State::Shut(until) = page.state { until } else { None }).min()
    }

    fn begin(&mut self) -> Result<()> {
        if self.helper.is_none() {
            self.count += 1;
            self.cookies = kept(&self.folder.join(COOKIES));
            let begin = Begin { folder: self.folder.clone(), cookies: self.cookies.clone().unwrap_or_default() };
            self.helper = Some(Helper::start(self.count, &begin, self.heard.clone())?);
        }
        Ok(())
    }

    fn keep(&mut self, cookies: Vec<Cookie>) {
        if self.cookies.as_ref().is_some_and(|were| *were != cookies) && keep(&self.folder.join(COOKIES), &cookies).is_some() {
            self.cookies = Some(cookies);
        }
    }
}

/// Nothing if the keyring does not give them now.
fn kept(file: &Path) -> Option<Vec<Cookie>> {
    let sealed = fs::read_to_string(file).unwrap_or_default();
    match secret::open_long(&sealed) {
        Some(text) => Some(serde_json::from_str(&text).unwrap_or_default()),
        None => (sealed.is_empty() || !secret::locked()).then(Vec::new),
    }
}

fn keep(file: &Path, cookies: &[Cookie]) -> Option<()> {
    let sealed = secret::seal_long(&serde_json::to_string(cookies).ok()?)?;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(file.parent()?).ok()?;
    let new = file.with_extension("new");
    File::options().write(true).create(true).truncate(true).mode(0o600).open(&new).ok()?.write_all(sealed.as_bytes()).ok()?;
    fs::rename(new, file).ok()
}

impl Open {
    fn is_wanted(&self) -> bool {
        self.seen.shown || !self.site.close
    }

    fn fails(&mut self, why: String) {
        let mut face = self.face.lock().unwrap();
        (face.picture, face.trouble) = (None, Some(why));
    }

    fn opening(&self, address: String) -> Opening {
        let Site { at, size, fps, css, mute, .. } = &self.site;
        Opening {
            address,
            file: if let At::File(file) = at { std::path::absolute(file).ok() } else { None },
            size: *size,
            fps: *fps,
            css: css.clone(),
            mute: *mute,
            seen: self.seen.shown && self.seen.looked,
            window: if let To::Window(window) = self.to { Some(window) } else { None },
        }
    }

    /// The picture that is ready. What comes before the page itself is none.
    fn take(&mut self) -> Option<Picture> {
        let (State::There(view), To::Pictures(gpu), size) = (&mut self.state, &self.to, self.site.size) else { return None };
        view.bytes.resize(size.0 as usize * size.1 as usize * 4, 0);
        view.room.as_ref().filter(|_| view.there)?.read_exact_at(&mut view.bytes, 0).ok()?;
        let canvas = self.pool.canvas(gpu, size, false).ok()?;
        gpu.fill(&canvas.picture.view, &view.bytes, size.0 * 4);
        // Otherwise they pile up in memory until somebody else has something to draw.
        gpu.queue().submit([]);
        Some(canvas.picture)
    }
}

/// Opens an address of the web, and nothing else, in the user's own browser.
pub fn open_address(address: &str) {
    if ["https://", "http://"].iter().any(|scheme| address.get(..scheme.len()).is_some_and(|a| a.eq_ignore_ascii_case(scheme))) {
        crate::net::show(address);
    }
}

/// Where a page is, as the engine wants it, or why it is nowhere.
fn address(at: &At) -> std::result::Result<String, String> {
    match at {
        At::File(file) => {
            if !file.is_file() {
                return Err(format!("There is no file {}", file.display()));
            }
            let whole = std::path::absolute(file).map_err(|e| say(&e.into()))?;
            let letter = |b: &u8| if b.is_ascii_alphanumeric() || b"/-._~".contains(b) { char::from(*b).to_string() } else { format!("%{b:02X}") };
            Ok(format!("file://{}", whole.as_os_str().as_bytes().iter().map(letter).collect::<String>()))
        }
        At::Web(address) => match address.trim() {
            "" => Err(String::new()),
            address => match address.split_once("://") {
                None => Ok(format!("https://{address}")),
                Some((scheme, _)) if ["http", "https"].iter().any(|s| scheme.eq_ignore_ascii_case(s)) => Ok(address.into()),
                Some(_) => Err("The address has to begin with https://".into()),
            },
        },
    }
}

/// Whether a page may go there. `home`: it is a file of the user's.
pub(crate) fn may_go(address: &str, home: bool) -> bool {
    match address.split_once(':').map_or("", |(scheme, _)| scheme) {
        // The last two are for its frames, and are made of what it has already.
        "https" | "http" | "about" | "blob" | "data" => true,
        "file" => home,
        _ => false,
    }
}

#[cfg(test)]
#[path = "../tests/page.rs"]
mod tests;
