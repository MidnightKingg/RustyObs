//! A whole OBS: its profiles, its scene collections and what is set for the program itself, from where OBS has them
//! on this computer or from any other folder. All of it is only read.

use std::fs;
use std::path::{Path, PathBuf};

use rusty_core::codec::{RECORDED, recorded};
use rusty_core::import::{About, Notes, note};
use rusty_core::keys::Hotkey;
use rusty_core::naming::{PARTS, USUAL};
use rusty_core::obs::{Ini, acts, combos};
use rusty_core::project::Size;
use rusty_core::rtmp::Address;
use rusty_core::{Codec, Container, Effort, TRACKS};
use rusty_win::secret;
use serde_json::Value;

use crate::look::TONES;
use crate::settings::{By, Coding, Colors, Decay, Platform, Prefs, Settings, Split, Way, When};

/// Something of OBS that can be brought along.
#[derive(Clone, PartialEq, Debug)]
pub struct One {
    pub name: String,
    /// The file of a scene collection, or the folder of a profile.
    pub at: PathBuf,
    pub wanted: bool,
    /// OBS uses this one.
    pub used: bool,
}

/// What there is in a folder.
#[derive(Default, Debug)]
pub struct Found {
    pub profiles: Vec<One>,
    pub scenes: Vec<One>,
    /// What is set for the program itself.
    pub program: Option<Ini>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty() && self.scenes.is_empty() && self.program.is_none()
    }
}

/// Where OBS keeps everything when it is installed.
pub fn installed() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("obs-studio")
}

/// Looks for what OBS has in `folder`: all of its settings, an OBS that was never installed, a copy of them, one
/// of the folders in them, or a single profile or some scene collections.
pub fn look(folder: &Path) -> Found {
    let inside = [folder.join("config").join("obs-studio"), folder.join("obs-studio")];
    let root = inside.iter().map(PathBuf::as_path).chain(folder.ancestors().take(4)).find(|root| root.join("basic").is_dir());
    let mut program = Ini::default();
    // The second one is what newer versions have beside the first.
    for name in ["global.ini", "user.ini"] {
        root.and_then(|root| fs::read(root.join(name)).ok()).iter().for_each(|bytes| program.add(bytes));
    }
    let is_used = |name: &str, key: &str| name.eq_ignore_ascii_case(program.word("Basic", key).trim_end_matches(".json"));
    let all = |of: &Path, take: &dyn Fn(&Path) -> Option<(String, bool)>| {
        let there = fs::read_dir(of).into_iter().flatten().flatten().map(|f| f.path());
        let mut all: Vec<One> = there.filter_map(|at| take(&at).map(|(name, used)| One { name, at, wanted: true, used })).collect();
        all.sort_by_key(|one| one.name.to_lowercase());
        all
    };
    let profile = |at: &Path| {
        let mut ini = Ini::default();
        ini.add(&fs::read(at.join("basic.ini")).ok()?);
        let folder = at.file_name().unwrap_or_default().to_string_lossy();
        Some((ini.get("General", "Name").unwrap_or(&folder).to_owned(), is_used(&folder, "ProfileDir")))
    };
    let scenes = |at: &Path| {
        let json = at.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
        let obs: Value = json.then(|| serde_json::from_slice(&fs::read(at).ok()?).ok()).flatten()?;
        obs["sources"].as_array()?;
        let stem = at.file_stem().unwrap_or_default().to_string_lossy();
        Some((obs["name"].as_str().unwrap_or(&stem).to_owned(), is_used(&stem, "SceneCollectionFile")))
    };
    let (mut profiles, scenes) = match root.map(|root| root.join("basic")) {
        Some(basic) => (all(&basic.join("profiles"), &profile), all(&basic.join("scenes"), &scenes)),
        None => (all(folder, &profile), all(folder, &scenes)),
    };
    if let (None, Some((name, used))) = (root, profile(folder)) {
        profiles.push(One { name, at: folder.to_owned(), wanted: true, used });
    }
    Found { profiles, scenes, program: (program != Ini::default()).then_some(program) }
}

/// A profile of OBS, and what OBS has in it although it belongs elsewhere here.
pub struct Profile {
    pub settings: Settings,
    pub canvas: Size,
    pub decay: Decay,
}

fn word<'a>(of: &'a Value, key: &str) -> &'a str {
    of[key].as_str().unwrap_or_default()
}

/// Reads the profile in `folder`. Stream keys only come along if the user wants that, and are encrypted at once.
pub fn profile(folder: &Path, keys: bool, notes: &mut Notes) -> Result<Profile, String> {
    let mut ini = Ini::default();
    ini.add(&fs::read(folder.join("basic.ini")).map_err(|e| format!("{} cannot be read: {e}", folder.display()))?);
    // OBS keeps the one before as well, for when a file was not written to its end.
    let json = |name: &str| -> Value { [name.to_owned(), format!("{name}.bak")].iter().find_map(|name| serde_json::from_slice(&fs::read(folder.join(name)).ok()?).ok()).unwrap_or_default() };
    let mut told = |about: About, what: String| note(notes, about, what);
    let advanced = ini.word("Output", "Mode") == "Advanced";
    let part = if advanced { "AdvOut" } else { "SimpleOutput" };
    let mut settings = Settings::default();

    let exact = match ini.whole("Video", "FPSType", 0) {
        0 => ini.word("Video", "FPSCommon").split(' ').next().and_then(|n| n.parse().ok()).unwrap_or(30.0),
        1 => ini.number("Video", "FPSInt", 30.0),
        _ => ini.number("Video", "FPSNum", 30.0) / ini.number("Video", "FPSDen", 1.0).max(1.0),
    };
    settings.fps = exact.round() as u32;
    if (exact - exact.round()).abs() > 0.001 {
        told(About::Other, format!("Video: {exact:.2} frames a second are {} here.", settings.fps));
    }
    let side = |name: &str, usual: u32| Some(ini.whole("Video", name, usual)).filter(|n| (16..=16_384).contains(n)).unwrap_or(usual);
    let canvas = (side("BaseCX", 1920), side("BaseCY", 1080));
    settings.height = Some(side("OutputCY", canvas.1)).filter(|h| *h < canvas.1).unwrap_or(0);
    if ini.word("Video", "ColorSpace").starts_with("2100") {
        told(About::Other, "Video: HDR is not made. Streams and recordings have ordinary colours.".into());
    }
    if ini.whole("Audio", "SampleRate", 48_000) != 48_000 {
        told(About::Other, "Audio: sound always has 48 kHz.".into());
    }
    if !matches!(ini.word("Audio", "ChannelSetup"), "" | "Stereo") {
        told(About::Other, format!("Audio: sound is always in stereo, not {}.", ini.word("Audio", "ChannelSetup")));
    }

    for (n, track) in settings.tracks.iter_mut().enumerate() {
        let n = n + 1;
        track.rate = if advanced { ini.whole(part, &format!("Track{n}Bitrate"), 160) } else { ini.whole(part, "ABitrate", 160) };
        track.name = if advanced { ini.word(part, &format!("Track{n}Name")).into() } else { String::new() };
        if track.rate > 192 {
            told(About::Other, "Audio: Windows encodes at most 192 thousand bits a second for each track.".into());
        }
    }
    if advanced {
        settings.stream_track = (ini.whole(part, "TrackIndex", 1).max(1) as usize - 1).min(TRACKS - 1);
    }

    let height = |filter: &str, old: &str, size: &str| {
        let scaled = ini.whole(part, filter, 0) != 0 || ini.yes(part, old, false);
        ini.word(part, size).split_once('x').and_then(|(_, h)| h.trim().parse().ok()).filter(|_| scaled).unwrap_or(0)
    };
    if advanced {
        let of = json("streamEncoder.json");
        settings.stream = Coding { height: height("RescaleFilter", "UseRescale", "RescaleRes"), ..coding(ini.word(part, "Encoder"), &of) };
        if of["bitrate"].is_null() {
            told(About::Other, "Output: OBS does not say how many bits a second the stream has. Check it.".into());
        }
    } else {
        let by = ini.word(part, "StreamEncoder");
        let effort = effort(ini.word(part, if by.starts_with("nvenc") { "NVENCPreset2" } else if by == "amd_av1" { "AMDAV1Preset" } else if by.starts_with("amd") { "AMDPreset" } else if by.starts_with("qsv") { "QSVPreset" } else { "Preset" }));
        settings.stream = Coding { codec: codec(by), rate: ini.whole(part, "VBitrate", 6000), effort, ..Coding::default() };
    }

    let film = advanced && ini.word(part, "RecType") == "FFmpeg";
    let file = ini.word(part, if film { "FFExtension" } else { "RecFormat2" }).to_owned();
    match ini.word(part, "RecQuality") {
        _ if film => {
            if !ini.yes(part, "FFOutputToFile", true) {
                told(About::Other, "Output: FFmpeg sends the recording to an address in OBS. Here it goes into a file. For another stream, add a destination.".into());
            }
            let by = ini.word(part, "FFVEncoder");
            settings.record_as(RECORDED.iter().find(|r| r.tools.iter().any(|t| t.name == by)).map_or(codec(by), |r| r.codec));
            (settings.steady, settings.record.rate, settings.record.height) = (true, ini.whole(part, "FFVBitrate", 6000), height("FFRescaleFilter", "FFUseRescale", "FFRescaleRes"));
        }
        _ if advanced && matches!(ini.word(part, "RecEncoder"), "" | "none") => settings.record_stream = true,
        _ if advanced => {
            let of = json("recordEncoder.json");
            let new = coding(ini.word(part, "RecEncoder"), &of);
            settings.record_as(new.codec);
            settings.record = Coding { height: height("RecRescaleFilter", "RecUseRescale", "RecRescaleRes"), profile: settings.record.profile.clone(), ..new };
            let how = word(&of, "rate_control").to_uppercase();
            let level = ["cqp", "crf", "cq_level", "target_quality", "icq_quality"].iter().find_map(|key| of[*key].as_f64());
            settings.steady = matches!(how.as_str(), "" | "CBR" | "VBR" | "ABR" | "CBR_LD_HQ" | "VBR_LAT" | "LOSSLESS");
            // The least that can be seen for H.264 is 12, and AV1 counts further.
            let (worst, best) = if settings.record.codec == Codec::Av1 { (58.0, 14.0) } else { (38.0, 12.0) };
            settings.quality = ((worst - level.unwrap_or(20.0)) / (worst - best) * 100.0).round().clamp(20.0, 95.0) as u32;
            if settings.steady && of["bitrate"].is_null() {
                (settings.steady, settings.quality) = (false, if how == "LOSSLESS" { 95 } else { 65 });
                told(About::Other, "Output: OBS does not say how many bits a second the recording has. It has as many here as its picture needs.".into());
            }
        }
        "" | "Stream" => settings.record_stream = true,
        "Lossless" => settings.record_as(Codec::UtVideo),
        quality => {
            settings.record_as(codec(ini.word(part, "RecEncoder")));
            settings.quality = if quality == "Small" { 58 } else { 85 };
        }
    }
    let wanted = match file.as_str() {
        f if f.contains("mp4") || f.is_empty() => Container::Mp4,
        f if f.contains("mov") => Container::Mov,
        "avi" => Container::Avi,
        "webm" => Container::Webm,
        _ => Container::Mkv,
    };
    let lossless = !advanced && ini.word(part, "RecQuality") == "Lossless";
    let codec = if settings.record_stream { Codec::H264 } else { settings.record.codec };
    if !lossless && recorded(codec).is_ok_and(|r| r.files.contains(&wanted)) {
        settings.file = wanted;
    }
    if matches!(file.as_str(), "flv" | "mpegts" | "hls") {
        told(About::Other, format!("Output: recordings are {} files, not {file}.", settings.file.name()));
    }

    let at = PathBuf::from(ini.word(part, if film { "FFFilePath" } else if advanced { "RecFilePath" } else { "FilePath" }));
    // One on another computer is not even looked for: that would tell it who the user is.
    let away = at.to_string_lossy().starts_with(['\\', '/']);
    if !away && at.is_dir() {
        settings.folder = at;
    } else if at != Path::new("") {
        told(About::Other, format!("Recordings: the folder {} is {}. They go to {}.", at.display(), if away { "on another computer" } else { "not there" }, settings.folder.display()));
    }
    settings.record_tracks = ini.whole(part, if film { "FFAudioMixes" } else { "RecTracks" }, 1) as u8;
    settings.naming.pattern = pattern(ini.get("Output", "FilenameFormatting").unwrap_or(USUAL));
    settings.naming.no_spaces = ini.yes(part, if film { "FFFileNameWithoutSpace" } else if advanced { "RecFileNameWithoutSpace" } else { "FileNameWithoutSpace" }, false);
    settings.split = Split {
        on: advanced && ini.yes(part, "RecSplitFile", false),
        by: match ini.word(part, "RecSplitFileType") {
            "Size" => By::Size,
            "Manual" => By::Hand,
            _ => By::Time,
        },
        minutes: ini.whole(part, "RecSplitFileTime", 15),
        megabytes: ini.whole(part, "RecSplitFileSize", 2048),
    };
    settings.replay.on = ini.yes(part, "RecRB", false);
    settings.replay.seconds = ini.whole(part, "RecRBTime", 20);
    settings.replay.megabytes = ini.whole(part, "RecRBSize", 512);
    settings.replay.prefix = ini.get("SimpleOutput", "RecRBPrefix").unwrap_or("Replay").into();
    settings.replay.suffix = ini.word("SimpleOutput", "RecRBSuffix").into();
    if ini.yes("Output", "DelayEnable", false) {
        settings.delay = ini.whole("Output", "DelaySec", 20);
    }
    settings.monitor = ini.get("Audio", "MonitoringDeviceId").filter(|id| *id != "default").unwrap_or_default().into();

    for (name, value) in ini.section("Hotkeys") {
        let of: Value = serde_json::from_str(value).unwrap_or_default();
        for (name, bindings) in of.as_object().into_iter().flatten().map(|(key, all)| (if key == "bindings" { name } else { key }, all)) {
            let acts = acts(name, 0);
            for combo in combos(bindings) {
                match combo {
                    Some(combo) if acts.iter().any(|act| act.of().is_none()) => settings.hotkeys.extend(acts.iter().map(|act| Hotkey { act: *act, combo })),
                    _ => told(About::Unknown, format!("the hotkey {name}")),
                }
            }
        }
    }
    // Always the same way round, and one key that does the same twice only once.
    settings.hotkeys.sort_by_key(|h| (h.act.name(), h.combo.key));
    settings.hotkeys.dedup();
    destination(&mut settings, &json("service.json"), keys, &mut told);
    if let login @ ("Twitch" | "YouTube") = ini.word("Auth", "Type").split(' ').next().unwrap_or_default() {
        told(About::Other, format!("Stream: OBS was logged in to {login}. Connect your account here too: Settings, Stream."));
    }

    let speed = ini.number("Audio", "MeterDecayRate", 23.53) as f32;
    let decay = [Decay::Fast, Decay::Medium, Decay::Slow].into_iter().min_by(|a, b| (a.speed() - speed).abs().total_cmp(&(b.speed() - speed).abs())).unwrap_or_default();
    Ok(Profile { settings: settings.mended(), canvas, decay })
}

/// The codec of an encoder of OBS or of FFmpeg.
fn codec(encoder: &str) -> Codec {
    let is = |names: &[&str]| names.iter().any(|name| encoder.contains(name));
    if is(&["av1"]) {
        Codec::Av1
    } else if is(&["hevc", "265"]) {
        Codec::Hevc
    } else {
        Codec::H264
    }
}

/// How much work an encoder does, by the names that all of them have for it.
fn effort(preset: &str) -> Effort {
    match preset {
        "ultrafast" | "superfast" | "p1" | "p2" | "p3" | "speed" | "TU6" | "TU7" => Effort::Low,
        "fast" | "medium" | "slow" | "slower" | "veryslow" | "p6" | "p7" | "quality" | "highQuality" | "TU1" | "TU2" | "TU3" => Effort::High,
        _ => Effort::Normal,
    }
}

/// What is set for an encoder. Which one it is, RustyObs finds out by itself: the best one that this computer has.
fn coding(encoder: &str, of: &Value) -> Coding {
    let usual = Coding::default();
    let whole = |key: &str| of[key].as_f64().map(|n| n as u32).filter(|n| *n > 0);
    let preset = ["preset2", "preset", "target_usage"].iter().map(|key| word(of, key)).find(|p| !p.is_empty()).unwrap_or_default();
    Coding { codec: codec(encoder), rate: whole("bitrate").unwrap_or(usual.rate), key: whole("keyint_sec").unwrap_or(usual.key), effort: effort(preset), ..usual }
}

/// A name for files with the signs that RustyObs has. OBS also knows those of other programs.
fn pattern(of: &str) -> String {
    const OTHERS: [(&str, &str); 10] = [("%CRES", "%RES"), ("%ORES", "%RES"), ("%Y", "%CCYY"), ("%y", "%YY"), ("%m", "%MM"), ("%d", "%DD"), ("%H", "%hh"), ("%I", "%II"), ("%M", "%mm"), ("%S", "%ss")];
    let (mut out, mut rest) = (String::new(), of);
    while let Some(first) = rest.chars().next() {
        let known = PARTS.iter().map(|(part, _)| (*part, *part)).chain(OTHERS).find(|(sign, _)| rest.starts_with(sign));
        let (sign, new) = known.unwrap_or((&rest[..first.len_utf8()], &rest[..first.len_utf8()]));
        out += new;
        rest = &rest[sign.len()..];
    }
    out
}

/// Where OBS streams to.
fn destination(settings: &mut Settings, service: &Value, keys: bool, told: &mut impl FnMut(About, String)) {
    let of = &service["settings"];
    let (name, server, key) = (word(of, "service"), word(of, "server"), word(of, "key"));
    let kind = word(service, "type");
    if kind.is_empty() {
        return;
    }
    if !kind.starts_with("rtmp") {
        return told(About::Unknown, format!("the service {kind} that OBS streams to"));
    }
    let address = Address::parse(server);
    let host = address.as_ref().map_or("", |a| a.host.as_str());
    let kick = Address::parse(Platform::Kick.server()).is_some_and(|a| a.host == host);
    let platform = if name.starts_with("Twitch") || host.ends_with(".twitch.tv") || host.ends_with(".contribute.live-video.net") || host == "ingest.global-contribute.live-video.net" {
        Platform::Twitch
    } else if name.starts_with("YouTube") || host.ends_with(".youtube.com") {
        Platform::YouTube
    } else if name.starts_with("Kick") || kick {
        Platform::Kick
    } else {
        Platform::Other
    };
    settings.add_destination(platform);
    let Some(new) = settings.destinations.last_mut() else { return };
    // As it was in OBS, and not as RustyObs would choose it.
    new.way = Way::Shared;
    let encrypted = address.is_some_and(|a| a.encrypted);
    if platform == Platform::Other {
        (new.name, new.server) = (name.into(), server.into());
        if !encrypted {
            told(About::Other, format!("Stream: the server of {} is not encrypted. Before anything is sent there, you have to allow it: Settings, Stream.", new.title()));
        }
    } else if encrypted {
        // For any other, RustyObs has an encrypted one of the same platform.
        new.server = server.into();
    }
    if of["use_auth"] == true {
        told(About::Other, format!("Stream: {} wants a user name and a password from OBS. RustyObs only sends a stream key.", new.title()));
    }
    match (keys && !key.is_empty()).then(|| secret::seal(key)) {
        Some(Some(sealed)) => new.sealed = sealed,
        Some(None) => told(About::Other, format!("Stream: Windows cannot encrypt the stream key of {}. Enter it again.", new.title())),
        None => told(About::Other, format!("Stream: the stream key of {} did not come along. Enter it in Settings, Stream.", new.title())),
    }
}

/// What is set for the program, instead of what `prefs` has. What OBS does not say is as it usually is there.
pub fn program(ini: &Ini, prefs: &mut Prefs) {
    let window = |name: &str, usual: bool| ini.yes("BasicWindow", name, usual);
    prefs.on_top = window("AlwaysOnTop", false);
    prefs.hidden = window("HideOBSWindowsFromCapture", false);
    prefs.toolbar = window("ShowContextToolbars", true);
    prefs.status_bar = window("ShowStatusBar", true);
    prefs.source_icons = window("ShowSourceIcons", true);
    prefs.scene_grid = window("gridMode", false);
    prefs.mixer_upright = window("VerticalVolumeControl", window("VerticalVolControl", true));
    prefs.ask_start_stream = window("WarnBeforeStartingStream", false);
    prefs.ask_stop_stream = window("WarnBeforeStoppingStream", false);
    prefs.ask_stop_record = window("WarnBeforeStoppingRecord", false);
    prefs.record_streams = window("RecordWhenStreaming", false);
    prefs.keep_recording = window("KeepRecordingWhenStreamStops", false);
    prefs.replay_streams = window("ReplayBufferWhileStreaming", false);
    prefs.keep_replay = window("KeepReplayBufferStreamStops", false);
    prefs.snap.on = window("SnappingEnabled", true);
    prefs.snap.edges = window("ScreenSnapping", true);
    prefs.snap.centre = window("CenterSnapping", false);
    prefs.snap.sources = window("SourceSnapping", true);
    prefs.snap.reach = ini.number("BasicWindow", "SnapDistance", 10.0) as f32;
    prefs.studio.on = window("PreviewProgramMode", false);
    prefs.studio.apart = window("SceneDuplicationMode", true);
    prefs.studio.swap = window("SwapScenesMode", true);
    prefs.studio.double = window("TransitionOnDoubleClick", false);
    prefs.studio.stacked = window("StudioPortraitLayout", false);
    prefs.studio.names = window("StudioModeLabels", true);
    prefs.layout.locked = window("DocksLocked", false);
    prefs.layout.tall = window("SideDocks", true);
    prefs.zoom = ini.whole("Appearance", "FontScale", 10) * 10;
    prefs.hotkeys = match ini.word("General", "HotkeyFocusType") {
        "DisableHotkeysInFocus" => When::Behind,
        "DisableHotkeysOutOfFocus" => When::InFront,
        _ => When::Always,
    };
    if let Some(tone) = TONES.iter().find(|tone| ini.word("Appearance", "Theme").contains(tone.name)) {
        prefs.theme = tone.name.into();
    }
    if ini.yes("Accessibility", "OverrideColors", false) {
        let color = |name: &str, usual: [u8; 3]| ini.get("Accessibility", name).and_then(|n| n.parse::<u32>().ok()).map_or(usual, |n| { let [r, g, b, _] = n.to_le_bytes(); [r, g, b] });
        let usual = Colors::default();
        prefs.colors = Colors {
            chosen: color("SelectRed", usual.chosen),
            cropped: color("SelectGreen", usual.cropped),
            over: color("SelectBlue", usual.over),
            quiet: color("MixerGreen", usual.quiet),
            loud: color("MixerYellow", usual.loud),
            hot: color("MixerRed", usual.hot),
        };
    }
    // Not shown: a page is only opened when the user shows its dock.
    let docks: Value = serde_json::from_str(ini.word("BasicWindow", "ExtraBrowserDocks")).unwrap_or_default();
    for dock in docks.as_array().into_iter().flatten() {
        let (name, url) = (word(dock, "title"), word(dock, "url"));
        let there = prefs.layout.pages.iter().any(|page| page.name == name && secret::open(&page.sealed).as_deref() == Some(url));
        if let Some(sealed) = (!url.is_empty() && !there).then(|| secret::seal(url)).flatten() {
            prefs.layout.add_page(name, sealed);
        }
    }
    *prefs = std::mem::take(prefs).mended();
}

#[cfg(test)]
mod tests {
    use rusty_core::keys::{Act, Combo, Held};
    use serde_json::json;

    use super::*;

    /// A folder for one test, with these files in it.
    fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let all = std::env::temp_dir().join(format!("rustyobs-obs-{name}-{}", std::process::id()));
        for (file, text) in files {
            let file = all.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        all
    }

    fn read(name: &str, ini: &str, more: &[(&str, &str)]) -> (Profile, Notes) {
        let (all, mut notes) = (folder(name, &[&[("basic.ini", ini)], more].concat()), Notes::new());
        let got = profile(&all, true, &mut notes).unwrap();
        fs::remove_dir_all(all).unwrap();
        (got, notes)
    }

    #[test]
    fn an_obs_is_found_from_every_folder_of_it() {
        let scene = |name: &str| json!({ "name": name, "sources": [] }).to_string();
        let (one, two) = (scene("My show"), scene("Other"));
        let all = folder("found", &[
            ("portable/config/obs-studio/global.ini", "[Basic]\nProfileDir=Old\nSceneCollectionFile=Other\n"),
            ("portable/config/obs-studio/user.ini", "[Basic]\nProfileDir=Fast.v2\nSceneCollectionFile=My_show\n"),
            ("portable/config/obs-studio/basic/profiles/Fast.v2/basic.ini", "[General]\nName=Fast: v2\n"),
            ("portable/config/obs-studio/basic/profiles/Old/basic.ini", ""),
            ("portable/config/obs-studio/basic/profiles/Empty/service.json", "{}"),
            ("portable/config/obs-studio/basic/scenes/My_show.json", &one),
            ("portable/config/obs-studio/basic/scenes/Other.json", &two),
            ("portable/config/obs-studio/basic/scenes/Other.json.bak", &two),
            ("portable/config/obs-studio/basic/scenes/broken.json", "{"),
            ("alone/basic.ini", "[General]\nName=Alone\n"),
            ("alone/scenes.json", &one),
        ]);
        let names = |all: &[One]| all.iter().map(|one| (one.name.clone(), one.used)).collect::<Vec<_>>();
        let root = all.join("portable").join("config").join("obs-studio");
        for from in [all.join("portable"), root.clone(), root.join("basic"), root.join("basic/scenes"), root.join("basic/profiles/Old"), all.join("portable/config")] {
            let found = look(&from);
            assert_eq!(names(&found.profiles), [("Fast: v2".into(), true), ("Old".into(), false)], "{from:?}");
            assert_eq!(names(&found.scenes), [("My show".into(), true), ("Other".into(), false)], "{from:?}");
            assert!(found.program.is_some());
        }
        let alone = look(&all.join("alone"));
        assert_eq!((names(&alone.profiles), names(&alone.scenes), alone.program), (vec![("Alone".into(), false)], vec![("My show".into(), false)], None));
        assert!(look(&all.join("not there")).is_empty());
        fs::remove_dir_all(all).unwrap();
    }

    #[test]
    fn a_simple_profile_comes_along() {
        let there = std::env::temp_dir();
        let ini = format!("[Video]\nBaseCX=2560\nBaseCY=1440\nOutputCX=1920\nOutputCY=1080\nFPSCommon=59.94\n[SimpleOutput]\nFilePath={}\nVBitrate=8000\nABitrate=320\nStreamEncoder=nvenc\nNVENCPreset2=p7\nRecQuality=Small\nRecEncoder=nvenc_hevc\nRecFormat2=hybrid_mov\nRecRB=true\nRecRBTime=45\nFileNameWithoutSpace=true\n[Output]\nFilenameFormatting=%Y-%m-%d %H.%M %CCYY 100%%\nDelayEnable=true\nDelaySec=7\n[Audio]\nMonitoringDeviceId=default\nMeterDecayRate=8.57\nSampleRate=44100\n[Hotkeys]\nOBSBasic.StartRecording={}\nReplayBuffer={}\nOBSBasic.StartVirtualCam={}\nOBSBasic.ShowContextBar={}\n",
            there.display().to_string().replace('\\', "\\\\"), r#"{"bindings":[{"control":true,"key":"OBS_KEY_F9"}]}"#, r#"{"ReplayBuffer.Save":[{"key":"OBS_KEY_NUM5"}]}"#, r#"{"bindings":[{"key":"OBS_KEY_F1"}]}"#, r#"{"bindings":[{"key":"OBS_KEY_F2"}]}"#);
        let (got, notes) = read("simple", &ini, &[]);
        let s = &got.settings;
        assert_eq!((got.canvas, s.height, s.fps, got.decay), ((2560, 1440), 1080, 60, Decay::Slow));
        assert_eq!((s.stream.codec, s.stream.rate, s.stream.effort, s.tracks[0].rate), (Codec::H264, 8000, Effort::High, 192));
        assert_eq!((s.record_stream, s.record.codec, s.quality, s.file, &s.folder), (false, Codec::Hevc, 58, Container::Mov, &there));
        assert_eq!((s.replay.on, s.replay.seconds, s.replay.prefix.as_str(), s.delay, s.monitor.as_str()), (true, 45, "Replay", 7, ""));
        assert_eq!((s.naming.pattern.as_str(), s.naming.no_spaces), ("%CCYY-%MM-%DD %hh.%mm %CCYY 100%%", true));
        let hot = |act, key, ctrl| Hotkey { act, combo: Combo { key, held: Held { ctrl, ..Held::default() } } };
        assert_eq!(s.hotkeys, [hot(Act::SaveReplay, 0x65, false), hot(Act::StartRecording, 0x78, true), hot(Act::StartCamera, 0x70, false)]);
        // The rate of the pictures, that of the sound, its quality, and a hotkey for what is not there.
        assert_eq!((notes[&About::Other].len(), notes[&About::Unknown].len(), s.destinations.len()), (3, 1, 0), "{notes:?}");
        // One in which nothing was ever changed records what is streamed.
        let (got, notes) = read("new", "[General]\nName=x\n", &[]);
        assert_eq!((got.settings.record_stream, got.settings.fps, got.settings.file, got.canvas, notes.len()), (true, 30, Container::Mp4, (1920, 1080), 0));
        let (got, _) = read("lossless", "[SimpleOutput]\nRecQuality=Lossless\n", &[]);
        assert!(recorded(got.settings.record.codec).unwrap().lossless && !got.settings.record_stream);
        // A login is only good for OBS itself.
        let (_, notes) = read("login", "[Auth]\nType=YouTube - RTMPS\n[YouTube]\nToken=secret\n", &[]);
        assert!(matches!(&notes[&About::Other][..], [one] if one.contains("logged in to YouTube.") && !one.contains("secret")), "{notes:?}");
    }

    #[test]
    fn an_advanced_profile_comes_along() {
        let ini = "[Output]\nMode=Advanced\n[Video]\nFPSType=2\nFPSNum=120\nFPSDen=1\n[AdvOut]\nEncoder=obs_nvenc_av1_tex\nRescaleFilter=3\nRescaleRes=1280x720\nTrackIndex=3\nRecEncoder=obs_nvenc_hevc_tex\nRecTracks=5\nRecFormat2=mkv\nTrack2Bitrate=128\nTrack2Name=Mic\nRecSplitFile=true\nRecSplitFileType=Size\nRecSplitFileSize=4000\nRecFilePath=\\\\\\\\nas\\\\films\n";
        let (stream, record) = (r#"{"bitrate":12000,"keyint_sec":4,"preset2":"p1"}"#, r#"{"rate_control":"CQP","cqp":18}"#);
        let (got, notes) = read("advanced", ini, &[("streamEncoder.json", stream), ("recordEncoder.json", record)]);
        let s = &got.settings;
        assert_eq!((s.fps, s.stream.codec, s.stream.rate, s.stream.key, s.stream.height, s.stream.effort), (120, Codec::Av1, 12_000, 4, 720, Effort::Low));
        assert_eq!((s.record.codec, s.steady, s.quality, s.file, s.record_tracks, s.stream_track), (Codec::Hevc, false, 77, Container::Mkv, 5, 2));
        assert_eq!((s.tracks[1].name.as_str(), s.tracks[1].rate, s.split.on, s.split.by, s.split.megabytes), ("Mic", 128, true, By::Size, 4000));
        // A folder on another computer is not asked for.
        assert_eq!(&s.folder, &Settings::default().folder);
        assert!(matches!(&notes[&About::Other][..], [one] if one.contains("on another computer")), "{notes:?}");
        // By FFmpeg, in a codec for editing.
        let (got, _) = read("ffmpeg", "[Output]\nMode=Advanced\n[AdvOut]\nRecType=FFmpeg\nFFVEncoder=prores_ks\nFFExtension=mov\nFFVBitrate=90000\nFFAudioMixes=3\n", &[]);
        assert_eq!((got.settings.record.codec, got.settings.file, got.settings.record_tracks, got.settings.record_stream), (Codec::ProRes, Container::Mov, 3, false));
        // The stream's own encoder, and a file that is not made here.
        let (got, notes) = read("same", "[Output]\nMode=Advanced\n[AdvOut]\nRecEncoder=none\nRecFormat2=flv\n", &[("streamEncoder.json", r#"{"bitrate":3000}"#)]);
        assert!(got.settings.record_stream && got.settings.file == Container::Mkv && notes[&About::Other].len() == 1, "{notes:?}");
    }

    #[test]
    fn a_stream_key_is_encrypted_at_once_or_stays_there() {
        let service = |of: Value| json!({ "type": "rtmp_common", "settings": of }).to_string();
        let to = |text: &str| {
            let (got, notes) = read("service", "", &[("service.json", text)]);
            (got.settings.destinations.into_iter().next(), notes)
        };
        let (new, notes) = to(&service(json!({ "service": "Twitch", "server": "rtmp://fra05.contribute.live-video.net/app", "key": "live_secret" })));
        let new = new.unwrap();
        // Without a server of its own it gets an encrypted one.
        assert_eq!((new.platform, new.server.as_str(), new.on, &new.way, notes.len()), (Platform::Twitch, "", true, &Way::Shared, 0));
        assert!(!new.sealed.contains("live_secret") && secret::open(&new.sealed).as_deref() == Some("live_secret"));
        for (service_name, server, platform, kept) in [
            ("YouTube - RTMPS", "rtmps://b.rtmps.youtube.com:443/live2", Platform::YouTube, true),
            ("Kick", "auto", Platform::Kick, false),
            ("", "rtmps://fa723fc1b171.global-contribute.live-video.net/app", Platform::Kick, true),
            ("", "rtmp://live-fra.twitch.tv/app", Platform::Twitch, false),
            ("Trovo", "rtmp://livepush.trovo.live/live/", Platform::Other, true),
        ] {
            let (new, notes) = to(&service(json!({ "service": service_name, "server": server, "key": "k" })));
            let new = new.unwrap();
            assert_eq!((new.platform, new.server.as_str()), (platform, if kept { server } else { "" }), "{server}");
            assert_eq!(notes.len(), usize::from(platform == Platform::Other), "{notes:?}");
        }
        let (none, notes) = to(&json!({ "type": "whip_custom", "settings": { "bearer_token": "whip_secret" } }).to_string());
        assert!(none.is_none() && notes[&About::Unknown].len() == 1 && !format!("{notes:?}").contains("whip_secret"));
        // Not wanted: it is nowhere, and that is said.
        let all = folder("no-key", &[("basic.ini", ""), ("service.json", &service(json!({ "service": "Twitch", "key": "live_secret" })))]);
        let mut notes = Notes::new();
        let got = profile(&all, false, &mut notes).unwrap();
        fs::remove_dir_all(all).unwrap();
        assert!(got.settings.destinations[0].sealed.is_empty() && notes[&About::Other].len() == 1 && !format!("{notes:?}").contains("live_secret"));
    }

    #[test]
    fn what_is_set_for_the_program_comes_along() {
        let mut ini = Ini::default();
        let docks = json!([{ "title": "Alerts", "url": "https://alerts.example/token-1", "uuid": "1" }, { "title": "", "url": "" }]).to_string();
        ini.add(format!("[BasicWindow]\nPreviewProgramMode=true\nSnapDistance=4.0\nSourceSnapping=false\nAlwaysOnTop=true\nRecordWhenStreaming=true\nExtraBrowserDocks={docks}\n[General]\nHotkeyFocusType=DisableHotkeysInFocus\n[Accessibility]\nOverrideColors=true\nSelectRed=65280\n[Appearance]\nFontScale=12\nTheme=com.obsproject.Yami.Light\n").as_bytes());
        let mut prefs = Prefs { profile: "Mine".into(), ..Prefs::default() };
        program(&ini, &mut prefs);
        assert_eq!((prefs.studio.on, prefs.on_top, prefs.record_streams, prefs.hotkeys, prefs.zoom, prefs.theme.as_str()), (true, true, true, When::Behind, 120, "Light"));
        assert_eq!((prefs.snap.reach, prefs.snap.sources, prefs.snap.edges, prefs.colors.chosen, prefs.profile.as_str()), (4.0, false, true, [0, 255, 0], "Mine"));
        assert_eq!((prefs.layout.pages.len(), prefs.layout.name(prefs.layout.all()[prefs.layout.all().len() - 1])), (1, "Alerts".into()));
        assert!(!serde_json::to_string(&prefs).unwrap().contains("token-1") && !prefs.layout.places.last().unwrap().shown, "it is not opened yet");
        // A second time adds nothing.
        program(&ini, &mut prefs);
        assert_eq!(prefs.layout.pages.len(), 1);
    }
}
