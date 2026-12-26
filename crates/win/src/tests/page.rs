use std::path::Path;

use super::*;

/// The engine, on Linux: that is this program once more.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "is begun by the others"]
fn pages_helper() {
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        help();
    }
}

/// The pixels of a picture, blue first, and how many bytes there are from one row to the next.
#[cfg(windows)]
fn pixels(gpu: &Gpu, picture: &Picture) -> (Vec<u8>, usize) {
    gpu.read_texture(&picture.texture, |data, pitch, _| (data.to_vec(), pitch)).unwrap()
}

#[cfg(unix)]
fn pixels(gpu: &Gpu, picture: &Picture) -> (Vec<u8>, usize) {
    (gpu.pixels(picture).unwrap(), picture.size.0 as usize * 4)
}

/// A page in a file, for as long as this is kept.
struct Written(PathBuf);

impl Written {
    fn new(name: &str, page: &str) -> Self {
        let file = std::env::temp_dir().join(format!("umbercast-win page {} {name}.html", std::process::id()));
        std::fs::write(&file, format!("<!doctype html><meta charset=utf-8>{page}")).unwrap();
        Self(file)
    }

    fn site(&self) -> Site {
        Site { at: At::File(self.0.clone()), size: (64, 64), fps: 30, css: String::new(), mute: true, close: false, refresh: false }
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        _ = std::fs::remove_file(&self.0);
    }
}

/// The engine with a folder of its own, which goes with it.
struct Test {
    gpu: Gpu,
    pages: Pages,
    folder: PathBuf,
    #[cfg(target_os = "macos")]
    _main: crate::helper::Main,
}

const ON: Seen = Seen { shown: true, on_air: true, looked: true };
const BLUE: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [0, 0, 255, 255];

impl Test {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("umbercast-win-pages-{}-{name}", std::process::id()));
        Self {
            gpu: Gpu::new().unwrap(),
            pages: Pages::start(folder.clone()),
            folder,
            #[cfg(target_os = "macos")]
            _main: crate::helper::Main::lend(),
        }
    }

    fn open(&self, site: Site) -> Page {
        let page = self.pages.open(&self.gpu, site);
        page.seen(ON);
        page
    }

    /// The pixels, blue first, at a quarter, half and three quarters of the middle row.
    fn look(&self, page: &Page) -> Option<[[u8; 4]; 3]> {
        let picture = page.picture()?;
        let ((data, pitch), wide, high) = (pixels(&self.gpu, &picture), picture.size.0 as usize, picture.size.1 as usize);
        Some([1, 2, 3].map(|n| data[high / 2 * pitch + wide * n / 4 * 4..][..4].try_into().unwrap()))
    }

    fn until(&self, page: &Page, what: &str, is: impl Fn(Option<[[u8; 4]; 3]>, Option<String>) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !is(self.look(page), page.trouble()) {
            assert!(Instant::now() < until, "{what}: {:?} {:?}", self.look(page), page.trouble());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn shows(&self, page: &Page, color: [u8; 4]) {
        self.until(page, "its colour", |look, _| look.is_some_and(|l| l[0] == color));
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        // The engine's processes have it open for a moment longer.
        let (nothing, folder) = (Pages::start(PathBuf::new()), self.folder.clone());
        self.pages = nothing;
        for _ in 0..100 {
            if !folder.exists() || std::fs::remove_dir_all(&folder).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn only_the_web_and_a_chosen_file_are_opened() {
    let web = |text: &str| address(&At::Web(text.into()));
    assert_eq!(web(" example.com/a?b=c "), Ok("https://example.com/a?b=c".into()));
    assert_eq!(web("HTTP://127.0.0.1:80/"), Ok("HTTP://127.0.0.1:80/".into()));
    for bad in ["", "  ", "file:///C:/Windows/win.ini", "file:///etc/passwd", "ms-settings://x", "javascript://x"] {
        assert!(web(bad).is_err(), "{bad}");
    }
    let file = Written::new("ñ 100%#", "");
    let home = address(&At::File(file.0.clone())).unwrap();
    assert!(home.starts_with("file:///") && ["%20", "%25", "%23"].iter().all(|c| home.contains(c)), "{home}");
    assert!(address(&At::File("C:/none.html".into())).is_err());
    #[cfg(unix)]
    for (to, from_web, from_file) in [("https://a.b/", true, true), ("about:blank", true, true), ("file:///etc/passwd", false, true), ("webkit://gpu", false, false), ("mailto:x", false, false), ("", false, false)] {
        assert_eq!((may_go(to, false), may_go(to, true)), (from_web, from_file), "{to}");
    }
    #[cfg(windows)]
    goes_only_there(&home);
}

#[cfg(windows)]
fn goes_only_there(home: &str) {
    for (to, from_web, from_file) in [("https://a.b/", true, true), ("about:blank", true, true), ("file:///C:/a", false, true), ("edge://crash", false, false), ("ms-word:x", false, false), ("", false, false)] {
        assert_eq!((may_go(to, None), may_go(to, Some(home))), (from_web, from_file), "{to}");
    }
    for other in ["file://server/share/a", "file:////server/share/a", "file:///share/a", "file:/a", "file:///\\\\server\\a"] {
        assert!(!may_go(other, Some(home)), "{other}");
    }
    // But for the one that the user's own page is on.
    let there = Some("file://nas/pages/a.html");
    assert_eq!(["file://nas/b.png", "file:///C:/b.png", "file://server/b.png"].map(|a| may_go(a, there)), [true, true, false]);
}

#[test]
#[cfg(windows)]
fn what_is_written_stays_a_text() {
    let calls = Touch::Write("\"}, {".into()).calls();
    assert_eq!(calls, [("Input.insertText", "{\"text\":\"\\\"}, {\"}".to_owned())]);
}

#[cfg(unix)]
#[test]
fn a_page_of_a_file_never_reads_all_that_the_user_has() {
    let all = std::env::temp_dir().join(format!("umbercast-win-homes-{}", std::process::id()));
    std::fs::create_dir_all(all.join("real/me/pack/pages")).unwrap();
    std::os::unix::fs::symlink(all.join("real"), all.join("home")).unwrap();
    for home in ["home/me", "real/me"].map(|home| all.join(home)) {
        for (file, wanted) in [("real/me/pack/pages/a.html", "real/me/pack"), ("home/me/pack/a.html", "home/me/pack"), ("real/me/a.html", "real/me/a.html"), ("home/a.html", "home/a.html")] {
            assert_eq!(beside(&all.join(file), &home), Some(&*all.join(wanted)), "{file} with {home:?}");
        }
    }
    std::fs::remove_dir_all(all).unwrap();
}

#[test]
fn a_page_that_is_not_there_says_so_without_the_engine() {
    let test = Test::new("none");
    let missing = test.open(Site { at: At::File("C:/none.html".into()), ..Written::new("none", "").site() });
    test.until(&missing, "why", |_, why| why.is_some_and(|w| w.contains("none.html")));
    let empty = test.open(Site { at: At::Web(String::new()), ..Written::new("none", "").site() });
    test.until(&empty, "nothing is wrong yet", |_, why| why.as_deref() == Some(""));
    assert!(!test.folder.exists());
}

#[test]
#[ignore = "starts the engine"]
fn a_page_is_seen_through_and_moves_at_its_pace() {
    // Half a green one, nothing, and one that changes with each picture of the page.
    let file = Written::new("pace", "<style>div{position:fixed;top:0;height:100%;width:25%}</style><div style='left:12%;background:rgba(0,255,0,.5)'></div>\
        <div id=n style='left:62%'></div><script>let n=0;(function f(){n=(n+8)%256;document.getElementById('n').style.background=`rgb(${n},0,255)`;requestAnimationFrame(f)})()</script>");
    let test = Test::new("pace");
    let page = test.open(Site { size: (640, 360), fps: 60, ..file.site() });
    test.until(&page, "all of it", |look, _| look.is_some_and(|l| l[2][3] == 255));
    let look = test.look(&page).unwrap();
    assert_eq!((look[0], look[1], look[2][0]), ([0, 128, 0, 128], [0; 4], 255));
    let count = |page: &Page| {
        let (until, mut last, mut new) = (Instant::now() + Duration::from_secs(2), None, 0);
        while Instant::now() < until {
            let look = test.look(page).map(|l| l[2]);
            new += u32::from(look != last);
            last = look;
            std::thread::sleep(Duration::from_millis(3));
        }
        new
    };
    let new = count(&page);
    assert!((90..=130).contains(&new), "{new} in 2 s");
    page.seen(Seen { looked: false, ..ON });
    std::thread::sleep(Duration::from_millis(200));
    assert!(count(&page) <= 1, "it rests while nobody looks");
    page.seen(ON);
    assert!(count(&page) > 60);
    drop(page);
    // Here the page always has something newer than what may be shown.
    let page = test.open(Site { size: (640, 360), fps: 20, ..file.site() });
    test.until(&page, "all of it", |look, _| look.is_some_and(|l| l[2][3] == 255));
    for _ in 0..10 {
        page.seen(Seen { looked: false, ..ON });
        std::thread::sleep(Duration::from_millis(150));
        let last = test.look(&page).unwrap();
        assert_eq!((last[0], last[2][3]), ([0, 128, 0, 128], 255), "its last picture stays");
        page.seen(ON);
        std::thread::sleep(Duration::from_millis(210));
    }
}

#[test]
#[ignore = "starts the engine"]
fn nothing_is_seen_before_the_page_is() {
    let file = Written::new("first", "<div style='position:fixed;top:0;left:0;width:40%;height:100%;background:rgb(0,255,0)'>");
    let test = Test::new("first");
    for round in 0..15 {
        let page = test.open(Site { fps: 60, ..file.site() });
        test.until(&page, "the page", |look, _| {
            look.is_some_and(|look| {
                assert_eq!(look[1..], [[0; 4]; 2], "round {round}");
                look[0] == GREEN
            })
        });
    }
}

#[test]
#[ignore = "starts the engine"]
fn a_page_gets_no_camera_and_asks_and_saves_nothing() {
    // Green once all of it was refused, and nothing waits for an answer.
    let file = Written::new("guard", "<body><script>onload=async()=>{\
        alert('hello');const said=[confirm('?')===false,prompt('?')===null,window.open('about:blank')===null];\
        said.push(await new Promise(r=>navigator.geolocation.getCurrentPosition(()=>r(false),e=>r(e.code===1))));\
        said.push(await navigator.mediaDevices.getUserMedia({audio:true}).then(()=>false,e=>e.name!=='AbortError'));\
        said.push(await Notification.requestPermission()==='denied');\
        const a=document.createElement('a');a.href=URL.createObjectURL(new Blob(['x']));a.download='umbercast-win-page.txt';document.body.append(a);a.click();\
        location.href='ms-settings:about';\
        setTimeout(()=>{document.body.style.background=said.every(x=>x)?'rgb(0,255,0)':'rgb('+said.map(x=>x?1:0).join('')+',0,0)'},500)}</script>");
    let test = Test::new("guard");
    // The user's own style is there too, and gives way to what the page sets on itself.
    let page = test.open(Site { css: "body{background:rgb(255,0,0)}".into(), ..file.site() });
    test.until(&page, "the answers", |look, _| look.is_some_and(|l| l[0][3] == 255 && l[0] != RED));
    assert_eq!(test.look(&page).unwrap()[0], GREEN);
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
    assert!(["Downloads", ""].iter().all(|folder| !Path::new(&home).join(folder).join("umbercast-win-page.txt").exists()));
}

/// The files in a folder and below it that have one of these in them.
fn holders(folder: &Path, words: &[Vec<u8>]) -> Vec<PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).flat_map(|at| {
        let named = words.iter().any(|w| at.to_string_lossy().as_bytes().windows(w.len()).any(|p| p == w));
        let holds = named || std::fs::read(&at).is_ok_and(|all| words.iter().any(|w| all.windows(w.len()).any(|p| p == w)));
        if at.is_dir() { holders(&at, words) } else { holds.then_some(at).into_iter().collect() }
    }).collect()
}

/// Windows' engine waits longer by itself.
#[cfg(unix)]
#[test]
#[ignore = "starts the engine, and takes 30 seconds"]
fn a_page_that_is_busy_for_a_while_is_left_alone() {
    let file = Written::new("busy", "<body style='height:100vh;background:rgb(0,0,255)' onclick='const t=Date.now(),far=n++?1e9:6000;while(Date.now()-t<far);document.body.style.background=`rgb(0,255,0)`'><script>let n=0</script>");
    let test = Test::new("busy");
    let page = test.open(file.site());
    test.shows(&page, BLUE);
    let click = || [Touch::Move(9.0, 9.0), Touch::Press(9.0, 9.0, 0, 1), Touch::Release(9.0, 9.0, 0, 1)].into_iter().for_each(|touch| page.touch(touch));
    click();
    test.shows(&page, GREEN);
    click();
    test.until(&page, "it never answers again", |_, why| why.is_some());
    test.shows(&page, BLUE);
}

/// A server on this computer: what it says to a request, and a line for the head of its answer. Returns its port.
fn serve(answer: impl Fn(&str) -> (&'static str, String) + Send + 'static) -> u16 {
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut one in server.incoming().flatten() {
            let mut asked = [0; 4096];
            let long = one.read(&mut asked).unwrap_or(0);
            let (head, page) = answer(&String::from_utf8_lossy(&asked[..long]));
            _ = write!(one, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
        }
    });
    port
}

/// Edge itself does this on Windows.
#[cfg(unix)]
#[test]
#[ignore = "starts the engine, and needs a keyring of its own"]
fn who_is_logged_in_stays_so_and_only_they_can_read_it() {
    // Green for whoever comes back with the first one, and only with that: the other is for this time.
    let port = serve(|asked| {
        let (known, now) = (asked.contains("login=Qx7ZsecretWord93"), asked.contains("now=1"));
        ("Set-Cookie: login=Qx7ZsecretWord93; Max-Age=86400; HttpOnly; SameSite=Lax\r\nSet-Cookie: now=1", format!("<body style='background:rgb({},{},255)'>", u8::from(now) * 255, u8::from(known) * 255))
    });
    // As the address of every page of the web is: only then is there a key.
    crate::secret::seal("an address").unwrap();
    let mut test = Test::new("cookies");
    let site = Site { at: At::Web(format!("http://127.0.0.1:{port}/")), ..Written::new("cookies", "").site() };
    let page = test.open(site.clone());
    test.shows(&page, BLUE);
    page.refresh();
    test.shows(&page, [255, 255, 255, 255]);
    // It is the only page, and still the others that the engine has are not lost with it.
    test.pages.order(crash(&page, false));
    test.until(&page, "it crashed", |look, _| look.is_none());
    test.shows(&page, [255, 255, 255, 255]);
    let file = test.folder.join(COOKIES);
    let until = Instant::now() + Duration::from_secs(10);
    while !file.exists() {
        assert!(Instant::now() < until, "they are kept");
        std::thread::sleep(Duration::from_millis(50));
    }
    // What keeps them in memory crashes, and what then comes from pages does not take the place of all there were.
    std::thread::sleep(Duration::from_millis(1500));
    let kept = std::fs::read(&file).unwrap();
    test.pages.order(Order::Forget);
    std::thread::sleep(Duration::from_millis(500));
    page.refresh();
    std::thread::sleep(Duration::from_millis(2500));
    assert!(std::fs::read(&file).unwrap() == kept, "they are as they were");
    drop(page);
    test.pages = Pages::start(test.folder.clone());
    let page = test.open(site);
    test.shows(&page, [255, 255, 0, 255]);
    assert_eq!(holders(&test.folder, &[b"Qx7ZsecretWord93".to_vec()]), Vec::<PathBuf>::new());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
#[ignore = "starts the engine"]
fn the_address_of_a_page_is_not_kept() {
    let port = serve(|_| ("Cache-Control: max-age=9999", "<body style='background:rgb(0,255,0)'><script>localStorage.setItem('kept','indeed')</script>".into()));
    let test = Test::new("kept");
    let secret = "Qx7ZsecretWord93";
    let site = Site { at: At::Web(format!("http://127.0.0.1:{port}/alert/{secret}?token={secret}")), ..Written::new("kept", "").site() };
    let page = test.open(site);
    test.shows(&page, GREEN);
    std::thread::sleep(Duration::from_secs(3));
    drop(page);
    std::thread::sleep(Duration::from_secs(4));
    let holds = |folder: &Path, word: &str| holders(folder, &[word.as_bytes().to_vec(), word.encode_utf16().flat_map(u16::to_le_bytes).collect()]);
    assert_eq!(holds(&test.folder, secret), Vec::<PathBuf>::new());
    #[cfg(not(target_os = "macos"))]
    assert!(!holds(&test.folder, "indeed").is_empty(), "what the page itself keeps stays");
    #[cfg(target_os = "macos")]
    for folder in ["WebKit", "Caches", "HTTPStorages", "Cookies"] {
        let folder = Path::new(&std::env::var_os("HOME").unwrap()).join("Library").join(folder);
        assert_eq!([holds(&folder, secret), holds(&folder, "indeed")].concat(), Vec::<PathBuf>::new(), "macOS writes nothing of it anywhere");
    }
}

#[cfg(windows)]
#[test]
#[ignore = "starts the engine"]
fn a_page_of_a_file_asks_no_other_computer() {
    let test = Test::new("other");
    let (own, there) = (std::env::temp_dir().join(format!("umbercast-win-{}-page.bmp", std::process::id())), Written::new("other", "<body style='background:rgb(0,0,255)'>"));
    // A blue picture of one pixel.
    let mut bmp = b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x01\0\0\0\x01\0\0\0\x01\0\x18\0".to_vec();
    bmp.extend([0; 24]);
    bmp.extend([255, 0, 0, 0]);
    std::fs::write(&own, bmp).unwrap();
    // This computer, as another one would be.
    let far = |file: &Path| {
        let path = file.to_str().unwrap().replace('\\', "/").replacen(':', "$", 1);
        assert!(Path::new(&format!("//127.0.0.1/{path}")).exists(), "Windows shares its drives with its administrators");
        format!("file://127.0.0.1/{}", path.replace(' ', "%20"))
    };
    let (picture, page) = (far(&own), far(&there.0));
    let parts = Written::new("parts", &format!("<style>img,iframe,div{{position:fixed;top:0;width:8px;height:64px;border:0}}</style><body style='background:rgb(255,0,0)'>\
        <img src='{picture}' alt='' style='left:12px'><iframe src='{page}' style='left:28px'></iframe><div style='left:44px;background:url({picture})'></div>\
        <img id=own src='{}' style='left:0'><script>onload=()=>own.naturalWidth&&setTimeout(()=>document.body.style.background='rgb(0,255,0)',300)</script>", address(&At::File(own.clone())).unwrap()));
    let opened = test.open(parts.site());
    // It turns green once its own picture is there.
    test.until(&opened, "all of it", |look, _| look.is_some_and(|l| l[0][1] == 255 || l[2][1] == 255 || l.contains(&BLUE)));
    assert!(!test.look(&opened).unwrap().contains(&BLUE), "{:?}", test.look(&opened));
    let goes = Written::new("goes", &format!("<body style='background:rgb(255,0,0)'><script>setTimeout(()=>location.href='{page}',100)</script>"));
    let opened = test.open(goes.site());
    test.shows(&opened, RED);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(test.look(&opened).unwrap()[0], RED);
    std::fs::remove_file(own).unwrap();
}

#[test]
#[ignore = "starts the engine"]
fn a_page_is_loaded_again_or_closed_as_it_is_seen() {
    let file = Written::new("reload", "<body style='margin:0;height:100vh'><script>document.body.style.background=performance.getEntriesByType('navigation')[0].type=='reload'?'rgb(0,255,0)':'rgb(0,0,255)'</script>");
    let test = Test::new("reload");
    let page = test.pages.open(&test.gpu, Site { refresh: true, ..file.site() });
    // Somebody edits its scene, which is no reason.
    page.seen(Seen { on_air: false, ..ON });
    test.shows(&page, BLUE);
    page.seen(ON);
    test.shows(&page, GREEN);
    let closes = test.open(Site { close: true, ..file.site() });
    test.shows(&closes, BLUE);
    closes.seen(Seen::default());
    test.until(&closes, "it is closed", |look, _| look.is_none());
    closes.seen(ON);
    test.shows(&closes, BLUE);
    closes.refresh();
    test.shows(&closes, GREEN);
}

/// Ends the process of a page, or of the whole engine.
fn crash(page: &Page, all: bool) -> Order {
    #[cfg(windows)]
    return Order::Call(page.id, if all { "Browser.crash" } else { "Page.crash" });
    #[cfg(unix)]
    Order::Crash(page.id, all)
}

#[test]
#[ignore = "starts the engine"]
fn a_page_that_crashes_or_is_not_there_comes_back() {
    let file = Written::new("crash", "<body style='background:rgb(0,0,255)'>");
    let test = Test::new("crash");
    let page = test.open(file.site());
    test.shows(&page, BLUE);
    // On a Mac there is no process that has all of them.
    for all in if cfg!(target_os = "macos") { &[false][..] } else { &[false, true] } {
        test.pages.order(crash(&page, *all));
        test.until(&page, "it says so", |look, why| look.is_none() && why.is_some());
        let since = Instant::now();
        test.shows(&page, BLUE);
        assert!(since.elapsed() > SOON / 2 && page.trouble().is_none(), "not at once, or it would never rest");
    }
    std::fs::remove_file(&file.0).unwrap();
    page.refresh();
    test.until(&page, "why it is not there", |_, why| why.is_some());
    std::fs::write(&file.0, "<body style='background:rgb(0,0,255)'>").unwrap();
    test.shows(&page, BLUE);
}

#[test]
#[ignore = "starts the engine"]
fn a_page_can_be_clicked_and_written_into() {
    let file = Written::new("touch", "<body style='margin:0;background:rgb(255,0,0)'><input id=i style='position:fixed;left:0;top:0;width:20px;height:20px;opacity:0'>\
        <form onsubmit='document.body.style.background=i.value==`hi \"you\"`?`rgb(0,255,0)`:`rgb(0,0,255)`;return false'></form><script>i.form||i.addEventListener('keydown',e=>e.key=='Enter'&&document.forms[0].requestSubmit())</script>");
    let test = Test::new("touch");
    let page = test.open(file.site());
    test.shows(&page, RED);
    for touch in [Touch::Move(10.0, 10.0), Touch::Press(10.0, 10.0, 0, 1), Touch::Release(10.0, 10.0, 0, 1), Touch::Write("hi \"you\"".into())] {
        page.touch(touch);
        // As a user does it: what is clicked and what is written go to the page on different ways.
        std::thread::sleep(Duration::from_millis(100));
    }
    let key = |down| Touch::Key { name: "Enter", key: 0x0D, down, shift: false, ctrl: false, alt: false };
    page.touch(key(true));
    page.touch(key(false));
    test.shows(&page, GREEN);
}

#[cfg(windows)]
#[test]
#[ignore = "starts the engine, and opens a window beside all displays"]
fn a_page_in_a_window_keeps_its_place() {
    use windows::Win32::Graphics::Gdi::{GetWindowRgn, PtInRegion};
    let main = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP, -9000, -9000, 600, 400, None, None, None, None) }.unwrap();
    _ = unsafe { ShowWindow(main, SW_SHOWNOACTIVATE) };
    let (file, test) = (Written::new("window", "<body style='background:blue'>"), Test::new("window"));
    let page = test.pages.dock(main.0 as isize, file.site());
    let child = || unsafe { GetWindow(main, GW_CHILD) }.ok().filter(|child| unsafe { IsWindowVisible(*child) }.as_bool());
    // The window answers what that of the page asks it, as the main one does.
    let wait = |what: &str, is: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(20);
        while !is() {
            assert!(Instant::now() < until, "{what}");
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    page.place(&Place { at: [100, 50, 300, 200], over: vec![[350, 40, 80, 60]] });
    wait("it is shown", &|| child().is_some());
    let mut rect = RECT::default();
    unsafe { GetWindowRect(child().unwrap(), &mut rect).unwrap() };
    assert_eq!(rect, RECT { left: -8900, top: -8950, right: -8600, bottom: -8750 });
    let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
    unsafe { GetWindowRgn(child().unwrap(), region) };
    let there = [(10, 10), (249, 10), (251, 10), (299, 49), (299, 51)].map(|(x, y)| unsafe { PtInRegion(region, x, y) }.as_bool());
    assert_eq!(there, [true, true, false, false, true], "what is over it is left out");
    test.pages.order(crash(&page, false));
    wait("nothing is seen of it", &|| child().is_none());
    wait("it comes back", &|| child().is_some());
    drop(page);
    wait("it is closed", &|| unsafe { GetWindow(main, GW_CHILD) }.is_err());
    unsafe {
        _ = DeleteObject(region.into());
        DestroyWindow(main).unwrap();
    }
}

/// With the real pointer and keyboard of this display: only where nobody uses them.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "starts the engine, and clicks and writes on the display"]
fn a_page_in_a_window_keeps_its_place_and_can_be_used() {
    use std::process::Command;

    use x11rb::connection::Connection;
    use x11rb::protocol::shape::SK;
    use x11rb::protocol::xfixes::ConnectionExt as _;
    use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, ImageFormat, MapState, WindowClass};
    let x = crate::desk::x().unwrap();
    _ = x.to.xfixes_query_version(5, 0).unwrap().reply();
    let main = x.to.generate_id().unwrap();
    let look = CreateWindowAux::new().override_redirect(1).background_pixel(0x00FF_FFFF);
    x.to.create_window(0, main, x.root, 100, 100, 600, 400, 0, WindowClass::INPUT_OUTPUT, 0, &look).unwrap().check().unwrap();
    x.to.map_window(main).unwrap().check().unwrap();
    let file = Written::new("window", "<body style='background:rgb(0,0,255)' onkeydown='if(event.key==`Enter`&&i.value==`hello`)document.body.style.background=`rgb(0,255,0)`'><input id=i style='position:fixed;left:0;top:0;width:100px;height:60px;opacity:0'>");
    let test = Test::new("window");
    let page = test.pages.dock(main as isize, file.site());
    let child = || x.to.query_tree(main).unwrap().reply().unwrap().children.into_iter().find(|w| x.to.get_window_attributes(*w).is_ok_and(|a| a.reply().is_ok_and(|a| a.map_state == MapState::VIEWABLE)));
    let pixel = |left: i16, top: i16| x.to.get_image(ImageFormat::Z_PIXMAP, x.root, 100 + left, 100 + top, 1, 1, u32::MAX).unwrap().reply().unwrap().data[..3].to_vec();
    let wait = |what: &str, is: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(20);
        while !is() {
            assert!(Instant::now() < until, "{what}: {:?}", pixel(150, 200));
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    page.place(&Place { at: [100, 50, 300, 200], over: vec![[350, 40, 80, 60]] });
    wait("it is shown", &|| child().is_some() && pixel(150, 200) == [255, 0, 0]);
    let at = x.to.get_geometry(child().unwrap()).unwrap().reply().unwrap();
    assert_eq!((at.x, at.y, at.width, at.height), (100, 50, 300, 200));
    let region = x.to.generate_id().unwrap();
    x.to.xfixes_create_region_from_window(region, child().unwrap(), SK::BOUNDING).unwrap();
    let parts = x.to.xfixes_fetch_region(region).unwrap().reply().unwrap().rectangles;
    let there = [(10, 10), (249, 10), (251, 10), (299, 49), (299, 51)].map(|(a, b)| parts.iter().any(|p| (p.x..p.x + p.width as i16).contains(&a) && (p.y..p.y + p.height as i16).contains(&b)));
    assert_eq!(there, [true, true, false, false, true], "what is over it is left out");
    assert_eq!(pixel(360, 60), [255; 3]);
    let user = |arguments: &[&str]| assert!(Command::new("xdotool").args(arguments).status().unwrap().success());
    user(&["mousemove", "220", "170", "click", "1"]);
    std::thread::sleep(Duration::from_millis(300));
    user(&["type", "hello"]);
    user(&["key", "Return"]);
    wait("it was written in", &|| pixel(150, 200) == [0, 255, 0]);
    let has_keys = || x.to.get_input_focus().unwrap().reply().unwrap().focus;
    assert_eq!(Some(has_keys()), child());
    crate::desk::take_keyboard(main as isize);
    wait("the main window has the keyboard again", &|| has_keys() == main);
    page.place(&Place { at: [0, 0, 500, 300], over: Vec::new() });
    wait("it is elsewhere", &|| pixel(450, 20) == [0, 255, 0]);
    page.place(&Place::default());
    wait("it has no place", &|| child().is_none());
    page.place(&Place { at: [100, 50, 300, 200], over: Vec::new() });
    wait("it has one again", &|| child().is_some());
    test.pages.order(crash(&page, false));
    wait("nothing is seen of it", &|| child().is_none());
    wait("it comes back", &|| child().is_some() && pixel(150, 200) == [255, 0, 0]);
    drop(page);
    wait("it is closed", &|| x.to.query_tree(main).unwrap().reply().unwrap().children.is_empty());
    x.to.destroy_window(main).unwrap().check().unwrap();
}

/// As a game does it. macOS then draws only what is said to belong on every space.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "starts the engine, and fills the display"]
fn a_page_goes_on_while_another_program_fills_the_display() {
    let file = Written::new("full", "<body style='margin:0;height:100vh'><script>let n=0;(function f(){n=(n+8)%256;document.body.style.background=`rgb(${n},0,255)`;requestAnimationFrame(f)})()</script>");
    let test = Test::new("full");
    let page = test.open(Site { fps: 60, ..file.site() });
    let moves = |page: &Page, when: &str| {
        test.until(page, when, |look, _| look.is_some());
        let (until, mut seen) = (Instant::now() + Duration::from_secs(1), std::collections::HashSet::new());
        while Instant::now() < until {
            seen.insert(test.look(page).unwrap()[0]);
            std::thread::sleep(Duration::from_millis(3));
        }
        assert!(seen.len() > 15, "{when}: {} in 1 s", seen.len());
    };
    moves(&page, "on the desktop");
    let mut other = crate::capture::tests::Other::start("Fills the display");
    std::thread::sleep(Duration::from_secs(3));
    other.tell("$.NSApplication.sharedApplication.activateIgnoringOtherApps(true); w.collectionBehavior = 128; w.toggleFullScreen($())");
    std::thread::sleep(Duration::from_secs(4));
    // It ends if it does not.
    other.tell("if (!(w.styleMask & 16384)) throw 'it does not fill it'");
    std::thread::sleep(Duration::from_secs(1));
    assert!(other.process.try_wait().unwrap().is_none());
    moves(&page, "while it is filled");
    moves(&test.open(Site { fps: 60, ..file.site() }), "opened while it is filled");
    drop(other);
    std::thread::sleep(Duration::from_secs(2));
    moves(&page, "on the desktop again");
}

/// Clicks and keys are only for this window: the pointer and the keyboard of the computer are left alone.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "starts the engine, and opens a window"]
fn a_page_in_a_window_keeps_its_place_and_can_be_used() {
    use objc2::rc::Retained;
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSBackingStoreType, NSColor, NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    use objc2_screen_capture_kit::{SCContentFilter, SCStreamOutputType};

    use crate::capture::{picture, settings, shape};
    use crate::kit::{Free, Stream, own, tidy};
    fn on_main<T: Send>(work: impl FnOnce(MainThreadMarker) -> T + Send) -> T {
        let mut done = None;
        dispatch2::DispatchQueue::main().exec_sync(|| done = Some(tidy(|| work(MainThreadMarker::new().unwrap()))));
        done.unwrap()
    }
    let file = Written::new("window", "<body style='background:rgb(0,0,255)' onkeydown='if(event.key==`Enter`)document.body.style.background={hello:`rgb(0,255,0)`,x:`rgb(255,0,0)`}[i.value]'><input id=i style='position:fixed;left:0;top:0;width:100px;height:60px;opacity:0'>");
    let test = Test::new("window");
    let main = on_main(|here| {
        let frame = NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(600.0, 400.0));
        let main = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(here), frame, NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered, false) };
        unsafe { main.setReleasedWhenClosed(false) };
        main.setBackgroundColor(Some(&NSColor::whiteColor()));
        main.orderFrontRegardless();
        Free(main)
    });
    let main = &main;
    let view = on_main(move |_| Retained::as_ptr(&main.0.contentView().unwrap()) as isize);
    let number = on_main(move |_| main.0.windowNumber());
    let page = test.pages.dock(view, file.site());
    let latest = Arc::<Mutex<Option<Picture>>>::default();
    let (to, gpu) = (latest.clone(), test.gpu.clone());
    let seen = tidy(|| {
        let main = unsafe { own().unwrap().windows() }.iter().find(|w| unsafe { w.windowID() } as isize == number).unwrap();
        let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &main) };
        Stream::start(&filter, &settings((600, 400), 60, false), SCStreamOutputType::Screen, move |_, buffer| {
            if shape(buffer).is_some() {
                *to.lock().unwrap() = picture(&gpu, buffer, false);
            }
        }).unwrap()
    });
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let Some(picture) = latest.lock().unwrap().clone() else { return [0; 4] };
        let (data, pitch) = pixels(&test.gpu, &picture);
        data[y * pitch + x * 4..][..4].try_into().unwrap()
    };
    let wait = |what: &str, at: (usize, usize), color: [u8; 4]| {
        let until = Instant::now() + Duration::from_secs(20);
        while pixel(at.0, at.1) != color {
            assert!(Instant::now() < until, "{what}: {:?} {:?}", pixel(at.0, at.1), page.trouble());
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    const WHITE: [u8; 4] = [255; 4];
    let middle = (150, 200);
    page.place(&Place { at: [100, 50, 300, 200], over: vec![[350, 40, 80, 60]] });
    wait("it is shown", middle, BLUE);
    assert_eq!([(98, 60), (102, 52), (102, 48), (348, 60), (352, 60), (398, 98), (398, 102), (102, 248), (102, 252)].map(|(x, y)| pixel(x, y) == BLUE), [false, true, false, true, false, false, true, true, false], "what is over it is left out");
    let hit = |x: f64, y: f64| on_main(move |_| Retained::as_ptr(&main.0.contentView().unwrap().hitTest(NSPoint::new(x, 400.0 - y)).unwrap()) as isize != view);
    assert_eq!([hit(90.0, 60.0), hit(110.0, 60.0), hit(360.0, 60.0)], [false, true, false], "a click on what is over it is not for it");
    for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
        on_main(move |_| main.0.sendEvent(&NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(kind, NSPoint::new(120.0, 330.0), NSEventModifierFlags::empty(), 0.0, number, None, 0, 1, 1.0).unwrap()));
        std::thread::sleep(Duration::from_millis(200));
    }
    let key = |sign: &str, code: u16, command: bool| {
        let sign = sign.to_owned();
        on_main(move |_| {
            let (held, sign) = (if command { NSEventModifierFlags::Command } else { NSEventModifierFlags::empty() }, NSString::from_str(&sign));
            let event = |kind| NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(kind, NSPoint::ZERO, held, 0.0, number, None, &sign, &sign, false, code).unwrap();
            if command {
                assert!(main.0.performKeyEquivalent(&event(NSEventType::KeyDown)), "it knows the key");
            } else {
                [NSEventType::KeyDown, NSEventType::KeyUp].into_iter().for_each(|kind| main.0.sendEvent(&event(kind)));
            }
        });
        std::thread::sleep(Duration::from_millis(100));
    };
    [("h", 4), ("e", 14), ("l", 37), ("l", 37), ("o", 31), ("\r", 36)].into_iter().for_each(|(sign, code)| key(sign, code, false));
    wait("it was written in", middle, GREEN);
    key("a", 0, true);
    [("x", 7), ("\r", 36)].into_iter().for_each(|(sign, code)| key(sign, code, false));
    wait("all of it was chosen, and written over", middle, RED);
    page.place(&Place { at: [0, 0, 500, 300], over: Vec::new() });
    wait("it is elsewhere", (450, 20), RED);
    page.place(&Place::default());
    wait("it has no place", middle, WHITE);
    page.place(&Place { at: [100, 50, 300, 200], over: Vec::new() });
    wait("it has one again", middle, RED);
    test.pages.order(crash(&page, false));
    wait("nothing is seen of it", middle, WHITE);
    wait("it comes back", middle, BLUE);
    drop(page);
    let until = Instant::now() + Duration::from_secs(20);
    while on_main(move |_| main.0.contentView().unwrap().subviews().count()) > 0 {
        assert!(Instant::now() < until, "it is closed");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(seen);
    on_main(move |_| main.0.close());
}
