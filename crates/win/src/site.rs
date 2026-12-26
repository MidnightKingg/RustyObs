//! What a web page is asked for, and what is done to it.

use std::path::PathBuf;

use umbercast_core::project::Size;

#[derive(Clone, PartialEq)]
pub enum At {
    /// An address. It is never written anywhere from here: that of an alert is as good as a password.
    Web(String),
    File(PathBuf),
}

/// A page, and how it is shown.
#[derive(Clone, PartialEq)]
pub struct Site {
    pub at: At,
    pub size: Size,
    pub fps: u32,
    /// Style of the user's, over the page's own.
    pub css: String,
    pub mute: bool,
    /// Closed while it is in no scene that is shown.
    pub close: bool,
    /// Loaded again each time viewers get to see it.
    pub refresh: bool,
}

/// Who needs a page.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[cfg_attr(unix, derive(serde::Serialize, serde::Deserialize))]
pub struct Seen {
    /// A scene that is shown has it.
    pub shown: bool,
    /// Viewers see that scene.
    pub on_air: bool,
    /// And there is anybody to look.
    pub looked: bool,
}

/// Where in the main window a page is, in pixels.
#[derive(Clone, PartialEq, Debug, Default)]
#[cfg_attr(unix, derive(serde::Serialize, serde::Deserialize))]
pub struct Place {
    /// Left, top, width and height.
    pub at: [i32; 4],
    /// What is over it, such as a menu. The page is a window of its own, so it has holes there.
    pub over: Vec<[i32; 4]>,
}

/// What a user does to a page that is only a picture.
#[derive(Clone, PartialEq, Debug)]
#[cfg_attr(unix, derive(serde::Serialize, serde::Deserialize))]
pub enum Touch {
    Move(f32, f32),
    /// Where, which button (0 left, 1 middle, 2 right), and how often in a row.
    Press(f32, f32, u8, u32),
    Release(f32, f32, u8, u32),
    /// Where, and how far to the right and down, in pixels.
    Wheel(f32, f32, f32, f32),
    Write(String),
    /// What pages call the key, the number that Windows gives it, and whether Shift, Ctrl and Alt are held with it.
    Key {
        #[cfg_attr(unix, serde(skip))]
        name: &'static str,
        key: u16,
        down: bool,
        shift: bool,
        ctrl: bool,
        alt: bool,
    },
}

/// Whether others in between can read what is sent to this address and comes from there.
pub fn is_open_to_others(address: &str) -> bool {
    let Some((scheme, rest)) = address.trim().split_once("://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
    let name = host.strip_prefix('[').and_then(|h| h.split(']').next()).unwrap_or(host.split(':').next().unwrap_or(""));
    scheme.eq_ignore_ascii_case("http") && !(name.eq_ignore_ascii_case("localhost") || name.starts_with("127.") || name == "::1")
}

/// A text as JavaScript and JSON have it.
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "for web pages, which the Mac does not have yet"))]
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            // Also the two that end a line in older engines.
            c if c < ' ' || matches!(c, '\u{2028}' | '\u{2029}') => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Puts this style over the page's own; not over those of its frames.
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "for web pages, which the Mac does not have yet"))]
pub(crate) fn dressed(css: &str) -> String {
    format!("if (window === top) {{ const sheet = new CSSStyleSheet(); sheet.replaceSync({}); document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet]; }}", quoted(css))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_style_stays_a_text() {
        assert_eq!(quoted("a\"b\\c\n\u{2028}é"), "\"a\\\"b\\\\c\\u000a\\u2028é\"");
    }

    #[test]
    fn it_is_known_what_others_can_read() {
        for open in ["http://a.b/c", " HTTP://a.b:80", "http://localhost@a.b/", "http://localhost.a.b"] {
            assert!(is_open_to_others(open), "{open}");
        }
        for own in ["https://a.b", "a.b", "http://localhost:8080/a", "http://127.0.0.1/", "http://[::1]:80/a", ""] {
            assert!(!is_open_to_others(own), "{own}");
        }
    }
}
