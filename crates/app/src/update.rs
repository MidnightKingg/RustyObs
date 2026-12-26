//! Whether there is a newer Umbercast, and how it gets here: from the releases of the project at GitHub, and from
//! nowhere else. Nothing is told about the user or the computer.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;
use umbercast_win::web::{Request, sha256};

use crate::accounts::Web;

const PROJECT: &str = env!("CARGO_PKG_REPOSITORY");
const MINE: &str = env!("CARGO_PKG_VERSION");
/// More than a setup ever has, so that nothing fills the memory.
const MOST: usize = 200 << 20;

/// A version that is newer than this one.
#[derive(Clone, PartialEq, Debug)]
pub struct Release {
    pub version: String,
    /// What is new since this one: each version with its notes, the newest first.
    pub news: Vec<(String, String)>,
    /// Where it can be read about.
    pub page: String,
    /// Its setup: the address, how large it is, and what has to come out when it is checked.
    setup: Option<(String, usize, String)>,
}

fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.strip_prefix('v').unwrap_or(version).split('.').map(|part| part.parse().ok()).collect();
    parts?.try_into().ok()
}

/// A line of the notes about a version.
#[derive(PartialEq, Debug)]
pub enum Line {
    Heading(String),
    Point(String),
    Text(String),
}

/// Takes notes apart that are written in Markdown, as those at GitHub are. What is not known stays as it is.
pub fn lines(notes: &str) -> Vec<Line> {
    let mut all = Vec::new();
    for line in notes.lines() {
        let said = line.trim_start_matches(['>', ' ']);
        // Only for the page at GitHub: its layout, pictures, and the marks of its notes.
        if ["<", "![", "[!"].iter().any(|mark| said.starts_with(mark)) {
            continue;
        }
        let text = plain(said.trim());
        let point = text.strip_prefix("- ").or(text.strip_prefix("* "));
        match (point, all.last_mut()) {
            _ if text.is_empty() => {}
            _ if text.starts_with('#') => all.push(Line::Heading(text.trim_start_matches('#').trim().into())),
            (Some(point), _) => all.push(Line::Point(point.trim().into())),
            // It goes on.
            (_, Some(Line::Point(before) | Line::Text(before))) if line.starts_with(' ') => *before += &format!(" {text}"),
            _ => all.push(Line::Text(text)),
        }
    }
    all
}

/// Without the marks for bold letters and code, and with the names of links in their place.
pub fn plain(line: &str) -> String {
    let (mut said, mut rest) = (String::new(), line);
    while let Some((before, link)) = rest.split_once('[') {
        let Some((name, after)) = link.split_once("](").and_then(|(name, on)| Some((name, on.split_once(')')?.1))) else { break };
        said += before;
        said += name;
        rest = after;
    }
    (said + rest).replace("**", "").replace('`', "")
}

/// Asks for the newest version. Nothing: this one is.
pub fn newest(web: &dyn Web) -> Result<Option<Release>, String> {
    let from = PROJECT.replace("https://github.com/", "https://api.github.com/repos/") + "/releases?per_page=30";
    let answer = web.ask(&Request::get(from).with("Accept", "application/vnd.github+json"))?;
    if answer.status != 200 {
        return Err(format!("GitHub does not say which version is the newest (error {}). Try again later.", answer.status));
    }
    let all: Vec<Value> = serde_json::from_str(&answer.text).map_err(|_| "GitHub does not say which version is the newest.")?;
    let text = |value: &Value, name: &str| value[name].as_str().unwrap_or_default().to_owned();
    let finished = |one: &Value| one["draft"] == false && one["prerelease"] == false;
    let mut newer: Vec<_> = all.into_iter().filter(finished).filter_map(|one| Some((number(&text(&one, "tag_name"))?, one))).filter(|(version, _)| Some(*version) > number(MINE)).collect();
    newer.sort_by_key(|(version, _)| std::cmp::Reverse(*version));
    let Some((_, said)) = newer.first() else { return Ok(None) };
    let name = |one: &Value| text(one, "tag_name").trim_start_matches('v').to_owned();
    let news = newer.iter().map(|(_, one)| (name(one), text(one, "body").chars().take(5000).collect())).collect();
    let (tag, version) = (text(said, "tag_name"), name(said));
    let (name, own) = (format!("Umbercast-{version}-Setup.exe"), format!("{PROJECT}/releases/download/"));
    let setup = said["assets"].as_array().into_iter().flatten().find(|file| text(file, "name") == name).and_then(|file| {
        let (from, size, sum) = (text(file, "browser_download_url"), file["size"].as_u64()? as usize, text(file, "digest").strip_prefix("sha256:")?.to_lowercase());
        // Only from the project itself, and only if it can be checked.
        (from.starts_with(&own) && size <= MOST && sum.len() == 64).then_some((from, size, sum))
    });
    Ok(Some(Release { page: format!("{PROJECT}/releases/tag/{tag}"), news, version, setup }))
}

/// Whether this program was put here by the setup. One that somebody built is not replaced.
#[cfg(windows)]
pub fn installed() -> bool {
    use umbercast_win::{install, registry};
    let here = std::env::current_exe().ok().and_then(|me| Some(me.parent()?.to_owned()));
    here.is_some() && here == registry::get(install::ENTRY, "InstallLocation").map(PathBuf::from)
}

/// Elsewhere there is no setup: the new version is on its page.
#[cfg(not(windows))]
pub fn installed() -> bool {
    false
}

/// Where the setup of the next version waits.
fn waits() -> PathBuf {
    std::env::temp_dir().join("Umbercast-Update.exe")
}

/// The one that brought this version is not needed any more.
pub fn tidy() {
    _ = std::fs::remove_file(waits());
}

impl Release {
    /// Whether it can be installed from here.
    pub fn fits(&self) -> bool {
        self.setup.is_some()
    }

    /// Fetches the setup and checks that it is whole and the right one. `got`: how many hundredths are here.
    pub fn fetch(&self, web: &dyn Web, got: &Arc<AtomicUsize>) -> Result<PathBuf, String> {
        let (from, size, sum) = self.setup.as_ref().ok_or("There is no setup for this version.")?;
        let bytes = web.fetch(from, *size, &mut |now| got.store(now * 100 / size.max(&1), Ordering::Relaxed))?;
        let is: String = sha256(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        if bytes.len() != *size || is != *sum {
            return Err("What came is not what GitHub says it should be, so it was thrown away. Try again.".into());
        }
        let file = waits();
        std::fs::write(&file, bytes).map_err(|e| format!("The setup cannot be saved: {e}"))?;
        Ok(file)
    }
}

/// Starts a setup that waits until this program has ended, replaces it and starts the new one.
pub fn begin(setup: PathBuf) -> std::io::Result<()> {
    std::process::Command::new(setup).arg("--update").current_dir(std::env::temp_dir()).spawn().map(drop)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::accounts::tests::Pretend;
    use serde_json::json;

    const NOTES: &str = "## Better sound\r\n\r\n- The **mixer** remembers its size, and `mute` works for all\r\n  tracks at once.\r\n- Starts faster.\r\n\r\nThanks to [everybody](https://example.com) who told about it.";

    /// What GitHub says about a version whose setup is `bytes`.
    pub fn release(version: &str, bytes: &[u8]) -> Value {
        let sum: String = sha256(bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        let name = format!("Umbercast-{version}-Setup.exe");
        json!({ "tag_name": format!("v{version}"), "draft": false, "prerelease": false, "body": NOTES, "assets": [
            { "name": "notes.txt", "size": 1, "digest": "sha256:00", "browser_download_url": "https://github.com/MidnightKingg/Umbercast/releases/download/x/notes.txt" },
            { "browser_download_url": format!("https://github.com/MidnightKingg/Umbercast/releases/download/v{version}/{name}"), "name": name, "size": bytes.len(), "digest": format!("sha256:{sum}") },
        ] })
    }

    pub const FROM: &str = "GET https://api.github.com/repos/MidnightKingg/Umbercast/releases?per_page=30";

    fn told(what: Value) -> Result<Option<Release>, String> {
        let web = Pretend::default();
        web.answer(FROM, 200, what);
        newest(&web)
    }

    #[test]
    fn only_a_newer_version_is_an_update() {
        assert_eq!(told(json!([])), Ok(None));
        for old in ["0.9.9", "1.0.0", MINE] {
            assert_eq!(told(json!([release(old, b"")])), Ok(None), "{old}");
        }
        for unfinished in ["draft", "prerelease"] {
            let mut said = release("99.0.0", b"");
            said[unfinished] = true.into();
            assert_eq!(told(json!([said])), Ok(None), "{unfinished}");
        }
        for new in ["1.0.10", "1.10.0", "2.0.0"] {
            if number(new) > number(MINE) {
                let found = told(json!([release(new, b"setup")])).unwrap().unwrap();
                assert_eq!((found.version.as_str(), found.fits()), (new, true));
                assert_eq!(found.page, format!("https://github.com/MidnightKingg/Umbercast/releases/tag/v{new}"));
            }
        }
        assert!(number("1.10.0") > number("1.9.9"));
        assert_eq!(told(json!([{ "tag_name": "newest" }, { "tag_name": "v2" }, 5])), Ok(None));
        assert!(told(json!({ "message": "?" })).is_err());
        let web = Pretend::default();
        web.answer(FROM, 404, json!({ "message": "Not Found" }));
        assert!(newest(&web).unwrap_err().contains("404"));
    }

    #[test]
    fn it_tells_what_is_new_in_every_version_since_this_one() {
        let found = told(json!([release("98.0.0", b"a"), release("99.1.0", b"b"), release("0.1.0", b"c"), release("99.0.0", b"d")])).unwrap().unwrap();
        assert_eq!(found.version, "99.1.0");
        assert_eq!(found.news.iter().map(|(version, _)| version.as_str()).collect::<Vec<_>>(), ["99.1.0", "99.0.0", "98.0.0"]);
        let (heading, point, text) = (|s: &str| Line::Heading(s.into()), |s: &str| Line::Point(s.into()), |s: &str| Line::Text(s.into()));
        assert_eq!(lines(&found.news[0].1), [heading("Better sound"), point("The mixer remembers its size, and mute works for all tracks at once."), point("Starts faster."), text("Thanks to everybody who told about it.")]);
        let page = "<p align=\"center\">\n  <img src=\"x\">\n</p>\n\n![The window](x.png)\n\n## \u{1F680} Install\n\n> [!NOTE]\n> It is **not** signed.\n\n```\ngh verify\n```";
        assert_eq!(lines(page), [heading("\u{1F680} Install"), text("It is not signed."), text("gh verify")]);
        assert_eq!(lines("a [b] (c)\n[d](e\n-\n- \n#"), [text("a [b] (c)"), text("[d](e"), text("-"), text("-"), heading("")]);
    }

    /// The release takes what is new from there.
    #[test]
    fn the_changelog_tells_of_this_version() {
        let log = include_str!("../../../CHANGELOG.md").replace("\r\n", "\n");
        let mine = log.split("\n## ").find(|part| part.starts_with(&format!("{MINE} ("))).expect("a part about this version");
        assert!(lines(mine).iter().any(|line| matches!(line, Line::Point(_))));
    }

    #[test]
    fn a_setup_from_elsewhere_or_that_cannot_be_checked_is_not_taken() {
        let change = |name: &str, value: Value| {
            let mut said = release("99.0.0", b"setup");
            said["assets"][1][name] = value;
            told(json!([said])).unwrap().unwrap().fits()
        };
        assert!(change("size", 5.into()));
        assert!(!change("browser_download_url", "https://example.com/Umbercast-99.0.0-Setup.exe".into()));
        assert!(!change("browser_download_url", "https://github.com/MidnightKingg/Umbercast.example.com/setup.exe".into()));
        assert!(!change("digest", Value::Null));
        assert!(!change("size", (MOST + 1).into()));
        assert!(!change("name", "Umbercast-99.0.0-Setup.zip".into()));
    }

    #[test]
    fn what_was_changed_on_the_way_is_thrown_away() {
        let web = Pretend::default();
        web.answer(FROM, 200, json!([release("99.0.0", b"setup")]));
        let found = newest(&web).unwrap().unwrap();
        for wrong in [&b"evil!"[..], b"set", b""] {
            *web.file.lock().unwrap() = wrong.to_vec();
            assert!(found.fetch(&web, &Arc::default()).unwrap_err().contains("thrown away"));
        }
    }
}
