//! How OBS writes down what is set: files with sections, and keys by their names.

use std::collections::HashMap;

use serde_json::Value;

use crate::keys::{Act, Combo, Held};
use crate::project::Id;

/// Names and values below `[sections]`.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Ini(HashMap<String, HashMap<String, String>>);

impl Ini {
    /// Takes what is in a file over what there is already.
    pub fn add(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes));
        let mut section = String::new();
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                section = name.to_owned();
            } else if let Some((name, value)) = line.split_once('=').filter(|_| !line.starts_with(['#', ';'])) {
                self.0.entry(section.clone()).or_default().insert(name.trim().to_owned(), plain(value.trim()));
            }
        }
    }

    pub fn section(&self, name: &str) -> impl Iterator<Item = (&str, &str)> {
        self.0.get(name).into_iter().flatten().map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// Nothing if it is empty: OBS means the same by both.
    pub fn get(&self, section: &str, name: &str) -> Option<&str> {
        self.0.get(section)?.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }

    pub fn word(&self, section: &str, name: &str) -> &str {
        self.get(section, name).unwrap_or_default()
    }

    pub fn yes(&self, section: &str, name: &str, usual: bool) -> bool {
        self.get(section, name).map_or(usual, |v| v.eq_ignore_ascii_case("true") || v == "1")
    }

    pub fn number(&self, section: &str, name: &str, usual: f64) -> f64 {
        self.get(section, name).and_then(|v| v.parse().ok()).filter(|n: &f64| n.is_finite()).unwrap_or(usual)
    }

    pub fn whole(&self, section: &str, name: &str, usual: u32) -> u32 {
        self.number(section, name, usual.into()) as u32
    }
}

/// A value without what keeps it on one line.
fn plain(value: &str) -> String {
    let (mut out, mut rest) = (String::new(), value.chars());
    while let Some(c) = rest.next() {
        let next = rest.clone().next();
        out.push(match (c, next) {
            ('\\', Some('n')) => '\n',
            ('\\', Some('r')) => '\r',
            ('\\', Some('\\')) => '\\',
            _ => {
                out.push(c);
                continue;
            }
        });
        rest.next();
    }
    out
}

/// The numbers that Windows has for the keys whose names do not say them.
const KEYS: [(&str, u16); 70] = [
    ("BACKSPACE", 0x08), ("TAB", 0x09), ("CLEAR", 0x0C), ("RETURN", 0x0D), ("SHIFT", 0x10), ("CONTROL", 0x11), ("ALT", 0x12), ("PAUSE", 0x13), ("CAPSLOCK", 0x14), ("ESCAPE", 0x1B),
    ("SPACE", 0x20), ("PAGEUP", 0x21), ("PAGEDOWN", 0x22), ("END", 0x23), ("HOME", 0x24), ("LEFT", 0x25), ("UP", 0x26), ("RIGHT", 0x27), ("DOWN", 0x28), ("PRINT", 0x2C),
    ("INSERT", 0x2D), ("DELETE", 0x2E), ("VK_LWIN", 0x5B), ("VK_RWIN", 0x5C), ("VK_APPS", 0x5D), ("NUMASTERISK", 0x6A), ("NUMPLUS", 0x6B), ("VK_SEPARATOR", 0x6C), ("NUMMINUS", 0x6D), ("NUMPERIOD", 0x6E),
    ("NUMSLASH", 0x6F), ("NUMLOCK", 0x90), ("SCROLLLOCK", 0x91), ("VK_LSHIFT", 0xA0), ("VK_RSHIFT", 0xA1), ("VK_LCONTROL", 0xA2), ("VK_RCONTROL", 0xA3), ("VK_LMENU", 0xA4), ("VK_RMENU", 0xA5), ("VK_BROWSER_BACK", 0xA6),
    ("VK_BROWSER_FORWARD", 0xA7), ("VK_BROWSER_REFRESH", 0xA8), ("VK_BROWSER_STOP", 0xA9), ("VK_BROWSER_SEARCH", 0xAA), ("VK_BROWSER_FAVORITES", 0xAB), ("VK_BROWSER_HOME", 0xAC), ("VK_VOLUME_MUTE", 0xAD), ("VK_VOLUME_DOWN", 0xAE), ("VK_VOLUME_UP", 0xAF), ("VK_MEDIA_NEXT_TRACK", 0xB0),
    ("VK_MEDIA_PREV_TRACK", 0xB1), ("VK_MEDIA_STOP", 0xB2), ("VK_MEDIA_PLAY_PAUSE", 0xB3), ("VK_LAUNCH_MAIL", 0xB4), ("VK_LAUNCH_MEDIA_SELECT", 0xB5), ("VK_LAUNCH_APP1", 0xB6), ("VK_LAUNCH_APP2", 0xB7), ("SEMICOLON", 0xBA), ("PLUS", 0xBB), ("COMMA", 0xBC),
    ("MINUS", 0xBD), ("PERIOD", 0xBE), ("SLASH", 0xBF), ("ASCIITILDE", 0xC0), ("BRACKETLEFT", 0xDB), ("BACKSLASH", 0xDC), ("BRACKETRIGHT", 0xDD), ("APOSTROPHE", 0xDE), ("VK_OEM_8", 0xDF), ("BACKSLASH_RT102", 0xE2),
];

fn key(name: &str) -> Option<u16> {
    let name = name.strip_prefix("OBS_KEY_")?;
    if let [one @ (b'0'..=b'9' | b'A'..=b'Z')] = name.as_bytes() {
        return Some((*one).into());
    }
    let numbered = |begin: &str| name.strip_prefix(begin)?.parse::<u16>().ok();
    match (numbered("F"), numbered("NUM"), numbered("MOUSE")) {
        (Some(n @ 1..=24), ..) => Some(0x6F + n),
        (_, Some(n @ 0..=9), _) => Some(0x60 + n),
        // The one in the middle comes after a number that is no button.
        (.., Some(n @ 1..=5)) => Some(if n < 3 { n } else { n + 1 }),
        _ => KEYS.iter().find(|(known, _)| *known == name).map(|(_, key)| *key),
    }
}

/// The keys that OBS has for one hotkey. Nothing for those that Umbercast does not know.
pub fn combos(bindings: &Value) -> Vec<Option<Combo>> {
    let held = |of: &Value, name: &str| of[name].as_bool().unwrap_or(false);
    let combo = |of: &Value| Some(Combo { key: key(of["key"].as_str()?)?, held: Held { ctrl: held(of, "control"), alt: held(of, "alt"), shift: held(of, "shift"), win: held(of, "command") } });
    bindings.as_array().into_iter().flatten().map(combo).collect()
}

/// What a hotkey of OBS does, for the scene or the source `id` if it belongs to one.
pub fn acts(name: &str, id: Id) -> Vec<Act> {
    vec![match name {
        "OBSBasic.StartStreaming" => Act::StartStream,
        "OBSBasic.StopStreaming" => Act::StopStream,
        // OBS has none of these two.
        "Umbercast.AddStreamDelay" => Act::AddDelay,
        "Umbercast.BackToLive" => Act::DropDelay,
        "Umbercast.HideEverything" => Act::HideAll,
        "Umbercast.ShowEverything" => Act::ShowAll,
        "OBSBasic.StartRecording" => Act::StartRecording,
        "OBSBasic.StopRecording" => Act::StopRecording,
        "OBSBasic.PauseRecording" => Act::Pause,
        "OBSBasic.UnpauseRecording" => Act::Unpause,
        "OBSBasic.SplitFile" => Act::SplitFile,
        "OBSBasic.AddChapterMarker" => Act::AddChapter,
        "OBSBasic.StartReplayBuffer" => Act::StartReplay,
        "OBSBasic.StopReplayBuffer" => Act::StopReplay,
        "OBSBasic.SaveReplayBuffer" | "ReplayBuffer.Save" => Act::SaveReplay,
        "OBSBasic.StartVirtualCam" => Act::StartCamera,
        "OBSBasic.StopVirtualCam" => Act::StopCamera,
        "OBSBasic.EnablePreviewProgram" => Act::StartStudioMode,
        "OBSBasic.DisablePreviewProgram" => Act::StopStudioMode,
        "OBSBasic.TogglePreviewProgram" => return vec![Act::StartStudioMode, Act::StopStudioMode],
        "OBSBasic.Transition" => Act::Transition,
        "OBSBasic.Screenshot" => Act::Screenshot,
        "OBSBasic.SelectedSourceScreenshot" => Act::ScreenshotSource,
        "OBSBasic.ResetStats" => Act::ResetStats,
        "OBSBasic.SelectScene" => Act::Scene(id),
        "libobs.mute" => Act::Mute(id),
        "libobs.unmute" => Act::Unmute(id),
        "libobs.push-to-mute" => Act::PushToMute(id),
        "libobs.push-to-talk" => Act::PushToTalk(id),
        "MediaSource.Play" => Act::Play(id),
        "MediaSource.Pause" => Act::Halt(id),
        "SlideShow.PlayPause" => return vec![Act::Play(id), Act::Halt(id)],
        "MediaSource.Restart" | "SlideShow.Restart" => Act::Restart(id),
        "MediaSource.Stop" | "SlideShow.Stop" => Act::End(id),
        "SlideShow.NextSlide" => Act::Next(id),
        "SlideShow.PreviousSlide" => Act::Previous(id),
        "hotkey_start" => Act::Grab(id),
        "hotkey_stop" => Act::LetGo(id),
        _ => return Vec::new(),
    }]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_file_with_sections_is_read() {
        let mut ini = Ini::default();
        ini.add("\u{FEFF}[General]\r\nName=My: show\r\n\r\n[Output]\nDelayEnable=true\nDelaySec=20\nPath=C:\\\\new\\\\rec\nEmpty=\n#Off=1\nnothing\n".as_bytes());
        ini.add(b"[Output]\nDelaySec=30\nJson={\"a\":\"b=c\"}\n");
        assert_eq!((ini.word("General", "Name"), ini.word("Output", "Path"), ini.word("Output", "Json")), ("My: show", r"C:\new\rec", r#"{"a":"b=c"}"#));
        assert_eq!((ini.yes("Output", "DelayEnable", false), ini.yes("Output", "Other", true), ini.whole("Output", "DelaySec", 1), ini.number("Output", "Empty", 2.5)), (true, true, 30, 2.5));
        assert_eq!((ini.get("Output", "Empty"), ini.get("Output", "#Off"), ini.section("Output").count()), (None, None, 5));
    }

    #[test]
    fn keys_have_the_numbers_of_windows() {
        // <https://learn.microsoft.com/windows/win32/inputdev/virtual-key-codes>
        for (name, number) in [("A", 0x41), ("7", 0x37), ("F1", 0x70), ("F24", 0x87), ("NUM0", 0x60), ("NUM9", 0x69), ("NUMPLUS", 0x6B), ("MOUSE1", 1), ("MOUSE2", 2), ("MOUSE3", 4), ("MOUSE5", 6), ("PAGEUP", 0x21), ("VK_MEDIA_PLAY_PAUSE", 0xB3)] {
            assert_eq!(key(&format!("OBS_KEY_{name}")), Some(number), "{name}");
        }
        assert!(["OBS_KEY_NONE", "OBS_KEY_F25", "OBS_KEY_NUM10", "OBS_KEY_MOUSE9", "F1", ""].iter().all(|n| key(n).is_none()));
        let bindings = json!([{ "key": "OBS_KEY_F9", "control": true, "shift": true }, { "control": true }]);
        assert_eq!(combos(&bindings), [Some(Combo { key: 0x78, held: Held { ctrl: true, shift: true, ..Held::default() } }), None]);
    }
}
