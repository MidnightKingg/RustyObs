//! What programs with the password may ask for and do, what they are told, and the dialog about it.
//!
//! Left out on purpose: everything that reads or changes the settings of the stream, of a source or of a profile, as
//! there are keys and addresses among them, and everything that writes a file where the program wants it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{DragValue, TextEdit, Ui};
use umbercast_core::filter::Filter;
use umbercast_core::keys::Act;
use umbercast_core::obs::acts;
use umbercast_core::project::{Id, Input, LOUDEST, Layer, Monitor, Project, Source};
use umbercast_core::transition::{LONGEST, SHORTEST, Transition, Way};
use umbercast_core::ws::base64;
use umbercast_win::clock::{SECOND, now};
use umbercast_win::player::{Order, Phase as Deck};
use umbercast_win::web::random;
use umbercast_win::secret::{self, KEEPER};
use umbercast_win::{ask, desk, draw, say};
use serde_json::{Value, json};

use super::dialogs::{answers, modal};
use super::sources::field;
use super::{Desk, look, quiet};
use crate::library::Shelf;
use crate::reel::{Phase, Status};
use crate::remote::{Answer, Ask, Reply, Server, VERSION, Wake, Wrong, code, group};
use crate::stage::Shows;

/// How long a scene or a source is drawn after a program asked for its picture: it will want the next one too.
const KEPT: Duration = Duration::from_secs(3);
/// Until a picture has to be there.
const DRAWN: Duration = Duration::from_secs(5);
/// Milliseconds in the unit of the clock.
const MILLI: i64 = SECOND / 1000;

#[derive(Default)]
pub struct Remote {
    server: Option<Server>,
    told: Option<Told>,
    /// Who waits for a picture, and since when.
    shots: Vec<(Ask, Shows, Instant)>,
    kept: Vec<(Shows, Instant)>,
    /// The last file of the replay buffer.
    pub(super) replay: Option<PathBuf>,
}

#[cfg(test)]
impl Remote {
    pub(super) fn is_off(&self) -> bool {
        self.server.is_none()
    }
}

/// What the programs know.
struct Told {
    project: Project,
    now: Now,
}

/// What is not in the project.
#[derive(Clone, PartialEq)]
struct Now {
    studio: bool,
    on: Id,
    preview: Id,
    passing: bool,
    profile: String,
    collection: String,
    /// In the words of the protocol.
    stream: &'static str,
    record: &'static str,
    replay: &'static str,
    camera: &'static str,
    file: Option<PathBuf>,
    saved: Option<PathBuf>,
    playing: Vec<(Id, Deck)>,
}

/// The settings of the server while they are edited.
pub(super) struct Serving {
    on: bool,
    pub port: u16,
    pub password: String,
    seen: bool,
}

/// The hotkeys that belong to no scene and no source, as OBS calls them, and two that it does not have.
const HOTKEYS: [&str; 24] = [
    "OBSBasic.StartStreaming",
    "OBSBasic.StopStreaming",
    "Umbercast.AddStreamDelay",
    "Umbercast.BackToLive",
    "Umbercast.HideEverything",
    "Umbercast.ShowEverything",
    "OBSBasic.StartRecording",
    "OBSBasic.StopRecording",
    "OBSBasic.PauseRecording",
    "OBSBasic.UnpauseRecording",
    "OBSBasic.SplitFile",
    "OBSBasic.AddChapterMarker",
    "OBSBasic.StartReplayBuffer",
    "OBSBasic.StopReplayBuffer",
    "ReplayBuffer.Save",
    "OBSBasic.StartVirtualCam",
    "OBSBasic.StopVirtualCam",
    "OBSBasic.EnablePreviewProgram",
    "OBSBasic.DisablePreviewProgram",
    "OBSBasic.TogglePreviewProgram",
    "OBSBasic.Transition",
    "OBSBasic.Screenshot",
    "OBSBasic.SelectedSourceScreenshot",
    "OBSBasic.ResetStats",
];

const REQUESTS: [&str; 89] = [
    "GetVersion",
    "GetStats",
    "BroadcastCustomEvent",
    "Sleep",
    "GetHotkeyList",
    "TriggerHotkeyByName",
    "GetSceneCollectionList",
    "SetCurrentSceneCollection",
    "GetProfileList",
    "SetCurrentProfile",
    "GetVideoSettings",
    "GetRecordDirectory",
    "GetSourceActive",
    "GetSourceScreenshot",
    "GetSourceFilterList",
    "GetSourceFilter",
    "SetSourceFilterEnabled",
    "GetSceneList",
    "GetGroupList",
    "GetCurrentProgramScene",
    "SetCurrentProgramScene",
    "GetCurrentPreviewScene",
    "SetCurrentPreviewScene",
    "GetInputList",
    "GetInputKindList",
    "GetSpecialInputs",
    "GetInputMute",
    "SetInputMute",
    "ToggleInputMute",
    "GetInputVolume",
    "SetInputVolume",
    "GetInputAudioMonitorType",
    "SetInputAudioMonitorType",
    "GetInputAudioBalance",
    "SetInputAudioBalance",
    "GetInputAudioSyncOffset",
    "SetInputAudioSyncOffset",
    "GetTransitionKindList",
    "GetSceneTransitionList",
    "GetCurrentSceneTransition",
    "SetCurrentSceneTransition",
    "SetCurrentSceneTransitionDuration",
    "GetCurrentSceneTransitionCursor",
    "TriggerStudioModeTransition",
    "SetTBarPosition",
    "GetSceneItemList",
    "GetGroupSceneItemList",
    "GetSceneItemId",
    "GetSceneItemSource",
    "GetSceneItemEnabled",
    "SetSceneItemEnabled",
    "GetSceneItemLocked",
    "SetSceneItemLocked",
    "GetSceneItemIndex",
    "GetVirtualCamStatus",
    "ToggleVirtualCam",
    "StartVirtualCam",
    "StopVirtualCam",
    "GetReplayBufferStatus",
    "ToggleReplayBuffer",
    "StartReplayBuffer",
    "StopReplayBuffer",
    "SaveReplayBuffer",
    "GetLastReplayBufferReplay",
    "GetStreamStatus",
    "ToggleStream",
    "StartStream",
    "StopStream",
    "GetRecordStatus",
    "ToggleRecord",
    "StartRecord",
    "StopRecord",
    "ToggleRecordPause",
    "PauseRecord",
    "ResumeRecord",
    "SplitRecordFile",
    "CreateRecordChapter",
    "GetMediaInputStatus",
    "SetMediaInputCursor",
    "OffsetMediaInputCursor",
    "TriggerMediaInputAction",
    "GetStudioModeEnabled",
    "SetStudioModeEnabled",
    "OpenInputPropertiesDialog",
    "OpenInputFiltersDialog",
    "GetMonitorList",
    "OpenVideoMixProjector",
    "OpenSourceProjector",
    "GetSceneSceneTransitionOverride",
];

const MONITORS: [(Monitor, &str); 3] = [(Monitor::Off, "OBS_MONITORING_TYPE_NONE"), (Monitor::Only, "OBS_MONITORING_TYPE_MONITOR_ONLY"), (Monitor::Both, "OBS_MONITORING_TYPE_MONITOR_AND_OUTPUT")];

/// What OBS calls this kind of source: programs show an icon for those they know.
fn kind(source: &Source) -> &'static str {
    match source {
        Source::Display { .. } => "monitor_capture",
        Source::Window { .. } => "window_capture",
        Source::Game(_) => "game_capture",
        Source::Webcam { .. } => "dshow_input",
        Source::Picture { .. } => "image_source",
        Source::Text(_) => "text_gdiplus_v3",
        Source::Color { .. } => "color_source_v3",
        Source::Media(_) => "ffmpeg_source",
        Source::Slides(_) => "slideshow",
        Source::Browser(_) => "browser_source",
        Source::Scene { .. } => "scene",
        Source::Group(_) => "group",
        Source::Desktop { .. } => "wasapi_output_capture",
        Source::Microphone { .. } => "wasapi_input_capture",
        Source::Program { .. } => "wasapi_process_output_capture",
    }
}

const KINDS: [&str; 13] = ["monitor_capture", "window_capture", "game_capture", "dshow_input", "image_source", "text_gdiplus_v3", "color_source_v3", "ffmpeg_source", "slideshow", "browser_source", "wasapi_output_capture", "wasapi_input_capture", "wasapi_process_output_capture"];

fn kind_of(way: &Way) -> &'static str {
    match way {
        Way::Cut => "cut_transition",
        Way::Fade => "fade_transition",
        Way::Slide { .. } => "slide_transition",
        Way::Swipe { .. } => "swipe_transition",
        Way::Color { .. } => "fade_to_color_transition",
        Way::Luma { .. } => "wipe_transition",
        Way::Stinger { .. } => "obs_stinger_transition",
    }
}

/// Numbers are only given once in a collection, to scenes, sources, transitions and all else.
fn uuid(id: Id) -> String {
    format!("00000000-0000-4000-8000-{id:012x}")
}

fn decibels(volume: f32) -> f64 {
    if volume > 0.0 { (f64::from(volume).log10() * 20.0).max(-100.0) } else { -100.0 }
}

/// Both in one.
fn with(mut all: Value, more: Value) -> Value {
    if let (Some(all), Value::Object(more)) = (all.as_object_mut(), more) {
        all.extend(more);
    }
    all
}

fn wrong(code: u16, why: impl Into<String>) -> Wrong {
    (code, why.into())
}

/// A field that has to be there, as `read` takes it.
fn need<'a, T>(data: &'a Value, name: &str, read: impl Fn(&'a Value) -> Option<T>) -> Result<T, Wrong> {
    match &data[name] {
        Value::Null => Err(wrong(code::MISSING, format!("{name} is missing."))),
        value => read(value).ok_or_else(|| wrong(code::TYPE, format!("{name} is of another type."))),
    }
}

/// A number between these.
fn between(data: &Value, name: &str, least: f64, most: f64) -> Result<f64, Wrong> {
    let number = need(data, name, Value::as_f64)?;
    (least..=most).contains(&number).then_some(number).ok_or_else(|| wrong(code::OUT_OF_RANGE, format!("{name} has to be from {least} to {most}.")))
}

/// Whether this is the one that a program means: by its UUID, or by its name if there is none.
fn meant(data: &Value, what: &str, id: Id, name: &str) -> bool {
    match data[format!("{what}Uuid")].as_str() {
        Some(wanted) => wanted == uuid(id),
        None => data[format!("{what}Name")].as_str() == Some(name),
    }
}

/// Why there is none.
fn nobody(data: &Value, what: &str) -> Wrong {
    let there = ["Uuid", "Name"].iter().any(|end| data[format!("{what}{end}")].is_string());
    if there { wrong(code::NOT_FOUND, format!("There is no such {what}.")) } else { wrong(code::MISSING, format!("{what}Name is missing.")) }
}

/// Scenes are what is meant by a name that a source has too: OBS has only one thing for both.
fn source_in(project: &Project, data: &Value) -> Result<(Id, String), Wrong> {
    let scenes = project.scenes.iter().map(|s| (s.id, &s.name));
    let all = scenes.chain(project.inputs.iter().map(|i| (i.id, &i.name)));
    all.into_iter().find(|(id, name)| meant(data, "source", *id, name)).map(|(id, name)| (id, name.clone())).ok_or_else(|| nobody(data, "source"))
}

fn scene_in(project: &Project, data: &Value) -> Result<Id, Wrong> {
    project.scenes.iter().find(|s| meant(data, "scene", s.id, &s.name)).map(|s| s.id).ok_or_else(|| nobody(data, "scene"))
}

/// All that have layers: scenes and groups.
fn places(project: &Project) -> impl Iterator<Item = (Id, &str, &[Layer], bool)> {
    let groups = project.inputs.iter().filter_map(|i| if let Source::Group(g) = &i.source { Some((i.id, i.name.as_str(), g.layers.as_slice(), true)) } else { None });
    project.scenes.iter().map(|s| (s.id, s.name.as_str(), s.layers.as_slice(), false)).chain(groups)
}

fn layers_in<'a>(project: &'a Project, data: &Value) -> Result<&'a [Layer], Wrong> {
    places(project).find(|(id, name, ..)| meant(data, "scene", *id, name)).map(|(_, _, layers, _)| layers).ok_or_else(|| nobody(data, "scene"))
}

fn layer_in<'a>(project: &'a Project, data: &Value) -> Result<(usize, &'a Layer), Wrong> {
    let (layers, id) = (layers_in(project, data)?, need(data, "sceneItemId", Value::as_u64)?);
    layers.iter().enumerate().find(|(_, l)| u64::from(l.id) == id).ok_or_else(|| wrong(code::NOT_FOUND, "There is no such item in this scene."))
}

fn scene_name(id: Id, name: &str) -> Value {
    json!({ "sceneName": name, "sceneUuid": uuid(id) })
}

fn input_name(input: &Input) -> Value {
    json!({ "inputName": input.name, "inputUuid": uuid(input.id) })
}

/// A layer that shows a scene shows that, not the source which Umbercast has for it.
fn source_of(project: &Project, layer: &Layer) -> Value {
    let input = project.input(layer.input);
    let scene = input.and_then(|i| if let Source::Scene { scene } = i.source { project.scenes.iter().find(|s| s.id == scene) } else { None });
    let (id, name) = scene.map(|s| (s.id, s.name.as_str())).or(input.map(|i| (i.id, i.name.as_str()))).unwrap_or_default();
    json!({ "sourceName": name, "sourceUuid": uuid(id) })
}

fn items(project: &Project, layers: &[Layer]) -> Vec<Value> {
    let one = |(at, layer): (usize, &Layer)| {
        let source = project.input(layer.input).map(|i| &i.source);
        let nested = source.is_some_and(Source::has_layers);
        let place = layer.place;
        with(
            source_of(project, layer),
            json!({
                "sceneItemId": layer.id,
                "sceneItemIndex": at,
                "sceneItemEnabled": layer.visible,
                "sceneItemLocked": layer.locked,
                "sceneItemBlendMode": "OBS_BLEND_NORMAL",
                "sceneItemTransform": { "positionX": place.x, "positionY": place.y, "width": place.w, "height": place.h, "rotation": layer.degrees },
                "sourceType": if nested { "OBS_SOURCE_TYPE_SCENE" } else { "OBS_SOURCE_TYPE_INPUT" },
                "inputKind": source.filter(|_| !nested).map(kind),
                "isGroup": if nested { Value::Bool(matches!(source, Some(Source::Group(_)))) } else { Value::Null },
            }),
        )
    };
    layers.iter().enumerate().map(one).collect()
}

/// The lowest first, as OBS gives them.
fn scenes(project: &Project) -> Vec<Value> {
    project.scenes.iter().rev().enumerate().map(|(at, s)| with(scene_name(s.id, &s.name), json!({ "sceneIndex": at }))).collect()
}

fn filter(at: usize, filter: &Filter) -> Value {
    // What it is set to stays here: there are files among it.
    json!({ "filterName": filter.name, "filterEnabled": filter.on, "filterIndex": at, "filterKind": filter.kind.label(), "filterSettings": {} })
}

fn transition(one: &Transition) -> Value {
    json!({ "transitionName": one.name, "transitionUuid": uuid(one.id) })
}

fn transition_full(one: &Transition) -> Value {
    let fixed = !one.way.is_timed();
    with(transition(one), json!({ "transitionKind": kind_of(&one.way), "transitionFixed": fixed, "transitionConfigurable": !matches!(one.way, Way::Cut | Way::Fade) }))
}

fn timecode(long: Duration) -> String {
    let all = long.as_secs();
    format!("{:02}:{:02}:{:02}.{:03}", all / 3600, all / 60 % 60, all % 60, long.subsec_millis())
}

type Event = (&'static str, u32, Value);

/// What is different in the scenes, as OBS says it.
fn changes(old: &Project, new: &Project) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    for (id, name, _, group) in places(old) {
        if !places(new).any(|(other, ..)| other == id) {
            out.push(("SceneRemoved", group::SCENES, with(scene_name(id, name), json!({ "isGroup": group }))));
        }
    }
    for input in old.inputs.iter().filter(|i| !i.source.has_layers() && new.input(i.id).is_none()) {
        out.push(("InputRemoved", group::INPUTS, input_name(input)));
    }
    for input in new.inputs.iter().filter(|i| !i.source.has_layers()) {
        let mut tell = |event, more| out.push((event, group::INPUTS, with(input_name(input), more)));
        let Some(was) = old.input(input.id) else {
            let kind = kind(&input.source);
            tell("InputCreated", json!({ "inputKind": kind, "unversionedInputKind": kind, "inputKindCaps": 0, "inputSettings": {}, "defaultInputSettings": {} }));
            continue;
        };
        if was.name != input.name {
            tell("InputNameChanged", json!({ "oldInputName": was.name }));
        }
        if was.muted != input.muted {
            tell("InputMuteStateChanged", json!({ "inputMuted": input.muted }));
        }
        if was.volume != input.volume {
            tell("InputVolumeChanged", volume(input));
        }
        if was.audio.monitor != input.audio.monitor {
            tell("InputAudioMonitorTypeChanged", json!({ "monitorType": monitor(input) }));
        }
        if was.audio.balance != input.audio.balance {
            tell("InputAudioBalanceChanged", json!({ "inputAudioBalance": input.audio.balance }));
        }
        if was.audio.offset != input.audio.offset {
            tell("InputAudioSyncOffsetChanged", json!({ "inputAudioSyncOffset": input.audio.offset }));
        }
    }
    for (id, name, layers, group) in places(new) {
        let place = scene_name(id, name);
        let Some((_, old_name, was, _)) = places(old).find(|(other, ..)| *other == id) else {
            out.push(("SceneCreated", group::SCENES, with(place.clone(), json!({ "isGroup": group }))));
            out.extend(layers.iter().enumerate().map(|(at, l)| created(new, &place, at, l)));
            continue;
        };
        if old_name != name {
            out.push(("SceneNameChanged", group::SCENES, with(place.clone(), json!({ "oldSceneName": old_name }))));
        }
        let of = |all: &[Layer], id| all.iter().any(|l: &Layer| l.id == id);
        for layer in was.iter().filter(|l| !of(layers, l.id)) {
            out.push(("SceneItemRemoved", group::ITEMS, with(with(place.clone(), source_of(old, layer)), json!({ "sceneItemId": layer.id }))));
        }
        for (at, layer) in layers.iter().enumerate() {
            let Some(before) = was.iter().find(|l| l.id == layer.id) else {
                out.push(created(new, &place, at, layer));
                continue;
            };
            if before.visible != layer.visible {
                out.push(("SceneItemEnableStateChanged", group::ITEMS, with(place.clone(), json!({ "sceneItemId": layer.id, "sceneItemEnabled": layer.visible }))));
            }
            if before.locked != layer.locked {
                out.push(("SceneItemLockStateChanged", group::ITEMS, with(place.clone(), json!({ "sceneItemId": layer.id, "sceneItemLocked": layer.locked }))));
            }
        }
        let order = |all: &[Layer], other: &[Layer]| all.iter().map(|l| l.id).filter(|id| of(other, *id)).collect::<Vec<_>>();
        if order(was, layers) != order(layers, was) {
            let all: Vec<Value> = layers.iter().enumerate().map(|(at, l)| json!({ "sceneItemId": l.id, "sceneItemIndex": at })).collect();
            out.push(("SceneItemListReindexed", group::ITEMS, with(place.clone(), json!({ "sceneItems": all }))));
        }
    }
    if scenes(old) != scenes(new) {
        out.push(("SceneListChanged", group::SCENES, json!({ "scenes": scenes(new) })));
    }
    let holders = new.scenes.iter().map(|s| (s.id, &s.name, &s.filters)).chain(new.inputs.iter().map(|i| (i.id, &i.name, &i.filters)));
    for (id, name, filters) in holders {
        let was = old.filters(id);
        let mut tell = |event, more| out.push((event, group::FILTERS, with(json!({ "sourceName": name }), more)));
        for gone in was.iter().filter(|w| !filters.iter().any(|f| f.id == w.id)) {
            tell("SourceFilterRemoved", json!({ "filterName": gone.name }));
        }
        for (at, one) in filters.iter().enumerate() {
            match was.iter().find(|w| w.id == one.id) {
                None => tell("SourceFilterCreated", with(filter(at, one), json!({ "defaultFilterSettings": {} }))),
                Some(before) => {
                    if before.name != one.name {
                        tell("SourceFilterNameChanged", json!({ "oldFilterName": before.name, "filterName": one.name }));
                    }
                    if before.on != one.on {
                        tell("SourceFilterEnableStateChanged", json!({ "filterName": one.name, "filterEnabled": one.on }));
                    }
                }
            }
        }
    }
    if old.transition.transition != new.transition.transition {
        out.extend(chosen(new).map(|t| ("CurrentSceneTransitionChanged", group::TRANSITIONS, transition(t))));
    }
    if old.transition.millis != new.transition.millis {
        out.push(("CurrentSceneTransitionDurationChanged", group::TRANSITIONS, json!({ "transitionDuration": new.transition.millis })));
    }
    out
}

fn created(project: &Project, place: &Value, at: usize, layer: &Layer) -> Event {
    ("SceneItemCreated", group::ITEMS, with(with(place.clone(), source_of(project, layer)), json!({ "sceneItemId": layer.id, "sceneItemIndex": at })))
}

fn chosen(project: &Project) -> Option<&Transition> {
    project.transitions.iter().find(|t| t.id == project.transition.transition)
}

fn volume(input: &Input) -> Value {
    json!({ "inputVolumeMul": input.volume, "inputVolumeDb": decibels(input.volume) })
}

fn monitor(input: &Input) -> &'static str {
    MONITORS.iter().find(|(m, _)| *m == input.audio.monitor).map_or("", |(_, name)| name)
}

/// The state of an output, as OBS calls it, and whether that counts as on.
fn output(state: &str) -> Value {
    let on = ["STARTED", "RESUMED", "RECONNECTED"].contains(&state);
    json!({ "outputActive": on, "outputState": format!("OBS_WEBSOCKET_OUTPUT_{state}") })
}

/// What happened to everything that is not in the scenes.
fn news(old: &Now, new: &Now, project: &Project) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    if old.studio != new.studio {
        out.push(("StudioModeStateChanged", group::UI, json!({ "studioModeEnabled": new.studio })));
    }
    let scene = |id| project.scenes.iter().find(|s| s.id == id).map(|s| scene_name(s.id, &s.name));
    let passing = |event| chosen(project).map(|t| (event, group::TRANSITIONS, transition(t)));
    if !old.passing && new.passing {
        out.extend(passing("SceneTransitionStarted"));
    }
    if old.on != new.on {
        out.extend(scene(new.on).map(|s| ("CurrentProgramSceneChanged", group::SCENES, s)));
    }
    if new.studio && (old.preview != new.preview || !old.studio) {
        out.extend(scene(new.preview).map(|s| ("CurrentPreviewSceneChanged", group::SCENES, s)));
    }
    if old.passing && !new.passing {
        out.extend(["SceneTransitionVideoEnded", "SceneTransitionEnded"].into_iter().filter_map(passing));
    }
    let text = |path: &Option<PathBuf>| path.as_ref().map(|p| p.display().to_string());
    if old.record != new.record {
        // Going on after a pause is a state of its own.
        let state = if old.record == "PAUSED" && new.record == "STARTED" { "RESUMED" } else { new.record };
        let file = if ["STARTED", "STOPPED"].contains(&state) { text(if new.file.is_some() { &new.file } else { &old.file }) } else { None };
        out.push(("RecordStateChanged", group::OUTPUTS, with(output(state), json!({ "outputPath": file }))));
    } else if let (Some(_), Some(file)) = (&old.file, &new.file)
        && old.file != new.file
    {
        out.push(("RecordFileChanged", group::OUTPUTS, json!({ "newOutputPath": file.display().to_string() })));
    }
    if old.stream != new.stream {
        let state = if old.stream == "RECONNECTING" && new.stream == "STARTED" { "RECONNECTED" } else { new.stream };
        out.push(("StreamStateChanged", group::OUTPUTS, output(state)));
    }
    for (event, before, after) in [("ReplayBufferStateChanged", old.replay, new.replay), ("VirtualcamStateChanged", old.camera, new.camera)] {
        if before != after {
            out.push((event, group::OUTPUTS, output(after)));
        }
    }
    if let Some(file) = new.saved.as_ref().filter(|_| old.saved != new.saved) {
        out.push(("ReplayBufferSaved", group::OUTPUTS, json!({ "savedReplayPath": file.display().to_string() })));
    }
    for (id, phase) in &new.playing {
        let before = old.playing.iter().find(|(other, _)| other == id).map(|(_, phase)| *phase);
        let event = match (before, phase) {
            (Some(Deck::Playing | Deck::Paused), Deck::Playing) => continue,
            (_, Deck::Playing) => "MediaInputPlaybackStarted",
            (Some(before), Deck::Ended) if before != Deck::Ended => "MediaInputPlaybackEnded",
            _ => continue,
        };
        out.extend(project.input(*id).map(|i| (event, group::MEDIA, input_name(i))));
    }
    out
}

impl Desk {
    /// Lets programs in, if the user wants it. `wake` tells the window that one asks for something.
    pub fn listen(&mut self, wake: Wake) {
        self.wake = Some(wake);
        self.start_server();
    }

    fn start_server(&mut self) {
        // The old one first: it may have the same port.
        self.remote = Remote { replay: self.remote.replay.take(), ..Remote::default() };
        let (true, Some(wake)) = (self.prefs.remote.on, self.wake.clone()) else { return };
        let Some(password) = secret::open(&self.prefs.remote.sealed) else {
            if secret::locked() {
                return self.notice("The WebSocket server does not run, as your keyring is locked or missing: its password is in there.");
            }
            self.prefs.remote.on = false;
            return self.notice(format!("The WebSocket server was turned off: {KEEPER} does not open its password. Choose another one under Tools."));
        };
        match Server::start(self.prefs.remote.port, &password, wake) {
            Ok(server) => self.remote.server = Some(server),
            Err(why) => self.notice(why),
        }
    }

    /// Does what programs ask for, and tells them what has changed.
    pub fn serve(&mut self) {
        while let Some(ask) = self.remote.server.as_ref().and_then(Server::asked) {
            if ask.kind == "GetSourceScreenshot" {
                self.want_shot(ask);
                continue;
            }
            let answer = self.answer(&ask.kind, &ask.data);
            self.direct();
            ask.answer(answer);
        }
        self.give_shots();
        self.tell_programs();
    }

    /// Scenes and sources whose pictures programs want.
    pub(super) fn wanted_shots(&mut self) -> Vec<Shows> {
        self.remote.kept.retain(|(_, since)| since.elapsed() < KEPT);
        self.remote.kept.iter().map(|(shows, _)| *shows).collect()
    }

    fn want_shot(&mut self, ask: Ask) {
        let wanted = source_in(&self.project, &ask.data).and_then(|(id, _)| {
            let shows = if self.project.scenes.iter().any(|s| s.id == id) { Shows::Scene(id) } else { Shows::Source(id) };
            shows.is_in(&self.project).then_some(shows).ok_or_else(|| wrong(code::KIND, "This source is only heard."))
        });
        match wanted {
            Ok(shows) => {
                self.remote.kept.retain(|(other, _)| *other != shows);
                self.remote.kept.push((shows, Instant::now()));
                self.remote.shots.push((ask, shows, Instant::now()));
            }
            Err(why) => ask.answer(Err(why)),
        }
    }

    fn give_shots(&mut self) {
        for (ask, shows, since) in std::mem::take(&mut self.remote.shots) {
            let Some(picture) = self.view.of(shows).cloned() else {
                if since.elapsed() < DRAWN {
                    self.remote.shots.push((ask, shows, since));
                } else {
                    ask.answer(Err(wrong(code::FAILED, "It has no picture yet.")));
                }
                continue;
            };
            let side = |name: &str| if ask.data[name].is_null() { Ok(None) } else { between(&ask.data, name, 8.0, 4096.0).map(|n| Some(n as u32)) };
            let made = need(&ask.data, "imageFormat", Value::as_str).and_then(|format| {
                let jpeg = match format {
                    "png" => false,
                    "jpg" | "jpeg" => true,
                    _ => return Err(wrong(code::WRONG, "imageFormat has to be png, jpg or jpeg.")),
                };
                let (w, h) = picture.size;
                let along = |n: u32, by: u32, to: u32| (u64::from(n) * u64::from(by) / u64::from(to.max(1))).clamp(1, 4096) as u32;
                let size = match (side("imageWidth")?, side("imageHeight")?) {
                    (Some(wide), Some(high)) => (wide, high),
                    (Some(wide), None) => (wide, along(wide, h, w)),
                    (None, Some(high)) => (along(high, w, h), high),
                    (None, None) => (w, h),
                };
                Ok((jpeg, size))
            });
            let gpu = self.studio.gpu.clone();
            ask.answer(made.map(|(jpeg, size)| {
                Reply::Later(Box::new(move || {
                    let bytes = draw::bytes(&gpu, &picture, size, jpeg).map_err(|e| wrong(code::FAILED, say(&e)))?;
                    Ok(json!({ "imageData": format!("data:image/{};base64,{}", if jpeg { "jpeg" } else { "png" }, base64(&bytes)) }))
                }))
            }));
        }
    }

    fn tell_programs(&mut self) {
        if self.remote.server.as_ref().is_none_or(|s| s.count() == 0) {
            self.remote.told = None;
            return;
        }
        let now = self.now();
        let Some(told) = &mut self.remote.told else {
            self.remote.told = Some(Told { project: self.project.clone(), now });
            return;
        };
        let mut all = Vec::new();
        let (profile, collection) = (&now.profile, &now.collection);
        if *profile != told.now.profile {
            all.push(("CurrentProfileChanging", group::CONFIG, json!({ "profileName": told.now.profile })));
            all.push(("ProfileListChanged", group::CONFIG, json!({ "profiles": Shelf::Profiles.names(self.saver.home(), profile) })));
            all.push(("CurrentProfileChanged", group::CONFIG, json!({ "profileName": profile })));
        }
        if *collection != told.now.collection {
            all.push(("CurrentSceneCollectionChanging", group::CONFIG, json!({ "sceneCollectionName": told.now.collection })));
            all.push(("SceneCollectionListChanged", group::CONFIG, json!({ "sceneCollections": Shelf::Scenes.names(self.saver.home(), collection) })));
            all.push(("CurrentSceneCollectionChanged", group::CONFIG, json!({ "sceneCollectionName": collection })));
        }
        if self.project != told.project {
            // The numbers mean something else in another collection.
            if told.now.collection == now.collection {
                all.extend(changes(&told.project, &self.project));
            } else {
                all.push(("SceneListChanged", group::SCENES, json!({ "scenes": scenes(&self.project) })));
            }
            told.project.clone_from(&self.project);
        }
        if told.now != now {
            all.extend(news(&told.now, &now, &self.project));
            told.now = now;
        }
        let Some(server) = &self.remote.server else { return };
        all.iter().for_each(|(event, of, data)| server.tell(event, *of, data));
    }

    fn now(&self) -> Now {
        let phases: Vec<Status> = self.broadcast.iter().flat_map(|b| &b.channels).map(|c| c.status.lock().unwrap().clone()).collect();
        let any = |phase| phases.iter().any(|s| s.phase == phase);
        let stream = match &self.broadcast {
            None => "STOPPED",
            Some(b) if b.leaving.is_some() => "STOPPING",
            _ if any(Phase::On) => "STARTED",
            _ if any(Phase::Again) => "RECONNECTING",
            _ => "STARTING",
        };
        let record = match self.recording.as_ref().map(|r| (r.phase(), r.paused())) {
            None | Some((Phase::Off, _)) => "STOPPED",
            Some((Phase::Stopping, _)) => "STOPPING",
            Some((Phase::Starting | Phase::Again, _)) => "STARTING",
            Some((Phase::On, paused)) => if paused { "PAUSED" } else { "STARTED" },
        };
        let on = |is| if is { "STARTED" } else { "STOPPED" };
        let playing = self.project.inputs.iter().filter(|i| i.source.is_played()).filter_map(|i| Some((i.id, self.played(i.id)?.player()?.status().phase))).collect();
        Now {
            studio: self.prefs.studio.on,
            on: self.program.on.scene.id,
            preview: self.project.current,
            passing: self.program.passing.is_some(),
            profile: self.prefs.profile.clone(),
            collection: self.prefs.collection.clone(),
            stream,
            record,
            replay: on(self.replay.is_some()),
            camera: on(self.camera_on()),
            file: self.recording.as_ref().map(|r| r.file()),
            saved: self.remote.replay.clone(),
            playing,
        }
    }

    /// Does something that hotkeys do too, if there is anything to do.
    fn ask_act(&mut self, act: Act, not: u16, why: &str) -> Result<(), Wrong> {
        if !self.can(act) {
            return Err(wrong(not, why));
        }
        self.act(act);
        let done = match act {
            Act::StartStream => self.broadcast.is_some(),
            Act::StartRecording => self.recording.is_some(),
            Act::StartReplay => self.replay.is_some(),
            // The user may still be asked for a password.
            Act::StartCamera => self.camera_on() || self.camera_comes.is_some(),
            _ => true,
        };
        done.then_some(()).ok_or_else(|| wrong(code::FAILED, "This cannot be started now. The window of Umbercast says why."))
    }

    fn answer(&mut self, request: &str, data: &Value) -> Answer {
        let nothing = Ok(Reply::Now(Value::Null));
        let say = |value| Ok(Reply::Now(value));
        let busy = "Not while something is streamed or recorded.";
        match request {
            "GetVersion" => say(with(
                json!({ "availableRequests": REQUESTS.as_slice(), "supportedImageFormats": ["png", "jpg", "jpeg"], "platform": std::env::consts::OS, "platformDescription": concat!("Umbercast ", env!("CARGO_PKG_VERSION")) }),
                json!({ "obsVersion": VERSION.0, "obsWebSocketVersion": VERSION.1, "rpcVersion": 1 }),
            )),
            "GetStats" => {
                use std::sync::atomic::Ordering::Relaxed;
                let shared = &self.studio.shared;
                let (frames, missed) = (shared.frames.load(Relaxed), shared.missed.load(Relaxed));
                let lost: u64 = self.recording.iter().map(|r| r.status.lock().unwrap().lost).chain(self.broadcast.iter().flat_map(|b| &b.channels).map(|c| c.status.lock().unwrap().lost)).sum();
                let room = ask::room(&self.settings.folder).unwrap_or(0);
                say(json!({
                    "cpuUsage": self.numbers.cpu,
                    "memoryUsage": self.numbers.memory as f64 / 1e6,
                    "availableDiskSpace": room as f64 / 1e6,
                    "activeFps": self.numbers.fps,
                    "averageFrameRenderTime": f64::from(shared.cost.load(Relaxed)) / 1000.0,
                    "renderSkippedFrames": missed,
                    "renderTotalFrames": frames + missed,
                    "outputSkippedFrames": lost,
                    "outputTotalFrames": frames,
                }))
            }
            "GetHotkeyList" => say(json!({ "hotkeys": HOTKEYS })),
            "TriggerHotkeyByName" => {
                let name = need(data, "hotkeyName", Value::as_str)?;
                let of = data["contextName"].as_str().and_then(|name| source_in(&self.project, &json!({ "sourceName": name })).ok());
                if of.is_none() && !HOTKEYS.contains(&name) {
                    return Err(wrong(code::NOT_FOUND, "There is no such hotkey."));
                }
                let act = acts(name, of.map_or(0, |(id, _)| id)).into_iter().find(|act| self.can(*act));
                act.into_iter().for_each(|act| self.act(act));
                nothing
            }
            "GetProfileList" => say(json!({ "currentProfileName": self.prefs.profile, "profiles": Shelf::Profiles.names(self.saver.home(), &self.prefs.profile) })),
            "GetSceneCollectionList" => say(json!({ "currentSceneCollectionName": self.prefs.collection, "sceneCollections": Shelf::Scenes.names(self.saver.home(), &self.prefs.collection) })),
            "SetCurrentProfile" | "SetCurrentSceneCollection" => {
                let (shelf, field) = if request == "SetCurrentProfile" { (Shelf::Profiles, "profileName") } else { (Shelf::Scenes, "sceneCollectionName") };
                let name = need(data, field, Value::as_str)?;
                // Only one that is there: the name becomes a part of a path.
                if !shelf.names(self.saver.home(), self.name_on(shelf)).iter().any(|n| n == name) {
                    return Err(wrong(code::NOT_FOUND, "There is none with this name."));
                }
                if self.name_on(shelf) != name {
                    if self.busy() {
                        return Err(wrong(code::RUNNING, busy));
                    }
                    self.switch(shelf, name.into());
                }
                nothing
            }
            "GetVideoSettings" => {
                let (canvas, out) = (self.project.canvas, self.settings.size(0, self.project.canvas));
                say(json!({ "fpsNumerator": self.settings.fps, "fpsDenominator": 1, "baseWidth": canvas.0, "baseHeight": canvas.1, "outputWidth": out.0, "outputHeight": out.1 }))
            }
            "GetRecordDirectory" => say(json!({ "recordDirectory": self.settings.folder.display().to_string() })),
            "GetMonitorList" => {
                let all: Vec<Value> = desk::displays().iter().enumerate().map(|(at, d)| json!({ "monitorIndex": at, "monitorName": d.label, "monitorWidth": d.size.0, "monitorHeight": d.size.1 })).collect();
                say(json!({ "monitors": all }))
            }
            "OpenVideoMixProjector" | "OpenSourceProjector" => {
                let shows = match data["videoMixType"].as_str() {
                    _ if request == "OpenSourceProjector" => {
                        let (id, _) = source_in(&self.project, data)?;
                        if self.project.scenes.iter().any(|s| s.id == id) { Shows::Scene(id) } else { Shows::Source(id) }
                    }
                    Some("OBS_WEBSOCKET_VIDEO_MIX_TYPE_PREVIEW") => Shows::Preview,
                    Some("OBS_WEBSOCKET_VIDEO_MIX_TYPE_PROGRAM") => Shows::Program,
                    Some("OBS_WEBSOCKET_VIDEO_MIX_TYPE_MULTIVIEW") => Shows::Multiview,
                    _ => return Err(wrong(code::WRONG, "There is no such videoMixType.")),
                };
                let display = match data["monitorIndex"].as_i64() {
                    None | Some(-1) => None,
                    Some(at) => Some(desk::displays().into_iter().nth(usize::try_from(at).unwrap_or(usize::MAX)).ok_or_else(|| wrong(code::NOT_FOUND, "There is no such display."))?.device),
                };
                self.project_on(shows, display);
                nothing
            }
            _ if request.contains("Scene") && !request.contains("Transition") => self.answer_scene(request, data),
            _ if request.contains("Source") || request == "GetGroupList" => self.answer_source(request, data),
            _ if request.contains("Input") || request.starts_with("Open") => self.answer_input(request, data),
            _ if request.contains("Transition") || request.contains("Studio") || request == "SetTBarPosition" => self.answer_studio(request, data),
            _ => self.answer_output(request, data),
        }
    }

    fn answer_scene(&mut self, request: &str, data: &Value) -> Answer {
        let say = |value| Ok(Reply::Now(value));
        let project = &self.project;
        let studio = self.prefs.studio.on;
        let named = |id: Id| project.scenes.iter().find(|s| s.id == id).map_or((String::new(), String::new()), |s| (s.name.clone(), uuid(s.id)));
        let (on, preview) = (named(self.program.on.scene.id), named(project.current));
        let no_studio = || wrong(code::NO_STUDIO, "The Studio Mode is off.");
        match request {
            "GetSceneList" => {
                let shown = |(name, uuid): (String, String)| if studio { (Value::from(name), Value::from(uuid)) } else { Default::default() };
                let preview = shown(preview);
                say(json!({ "currentProgramSceneName": on.0, "currentProgramSceneUuid": on.1, "currentPreviewSceneName": preview.0, "currentPreviewSceneUuid": preview.1, "scenes": scenes(project) }))
            }
            "GetCurrentProgramScene" => say(json!({ "sceneName": on.0, "sceneUuid": on.1, "currentProgramSceneName": on.0, "currentProgramSceneUuid": on.1 })),
            "GetCurrentPreviewScene" if !studio => Err(no_studio()),
            "GetCurrentPreviewScene" => say(json!({ "sceneName": preview.0, "sceneUuid": preview.1, "currentPreviewSceneName": preview.0, "currentPreviewSceneUuid": preview.1 })),
            "SetCurrentProgramScene" => {
                let id = scene_in(project, data)?;
                if studio { self.put_on(id) } else { self.show_scene(id) }
                say(Value::Null)
            }
            "SetCurrentPreviewScene" => {
                let id = scene_in(project, data)?;
                if !studio {
                    return Err(no_studio());
                }
                self.show_scene(id);
                say(Value::Null)
            }
            "GetSceneItemList" | "GetGroupSceneItemList" => say(json!({ "sceneItems": items(project, layers_in(project, data)?) })),
            "GetSceneItemId" => {
                let wanted = need(data, "sourceName", Value::as_str)?;
                let mut all: Vec<Id> = layers_in(project, data)?.iter().filter(|l| source_of(project, l)["sourceName"] == wanted).map(|l| l.id).collect();
                let at = data["searchOffset"].as_i64().unwrap_or(0);
                // -1 is the uppermost.
                if at < 0 {
                    all.reverse();
                }
                let id = all.get(at.max(0) as usize).ok_or_else(|| wrong(code::NOT_FOUND, "This source is not in the scene."))?;
                say(json!({ "sceneItemId": id }))
            }
            "GetSceneItemSource" => say(source_of(project, layer_in(project, data)?.1)),
            "GetSceneItemEnabled" => say(json!({ "sceneItemEnabled": layer_in(project, data)?.1.visible })),
            "GetSceneItemLocked" => say(json!({ "sceneItemLocked": layer_in(project, data)?.1.locked })),
            "GetSceneItemIndex" => say(json!({ "sceneItemIndex": layer_in(project, data)?.0 })),
            "SetSceneItemEnabled" | "SetSceneItemLocked" => {
                let id = layer_in(project, data)?.1.id;
                let locks = request == "SetSceneItemLocked";
                let on = need(data, if locks { "sceneItemLocked" } else { "sceneItemEnabled" }, Value::as_bool)?;
                self.project.all_layers_mut().filter(|l| l.id == id).for_each(|l| *(if locks { &mut l.locked } else { &mut l.visible }) = on);
                say(Value::Null)
            }
            _ => Err(unknown(request)),
        }
    }

    fn answer_source(&mut self, request: &str, data: &Value) -> Answer {
        let say = |value| Ok(Reply::Now(value));
        let project = &self.project;
        match request {
            "GetGroupList" => say(json!({ "groups": places(project).filter(|p| p.3).map(|p| p.1).collect::<Vec<_>>() })),
            "GetSourceActive" => {
                let (id, _) = source_in(project, data)?;
                let on = &self.program.on;
                let active = on.scene.id == id || on.within().shows(&on.scene.layers, id);
                let shown = active || self.prefs.studio.on && (project.current == id || project.within().shows(&project.scene().layers, id));
                say(json!({ "videoActive": active, "videoShowing": shown }))
            }
            "GetSourceFilterList" => {
                let (id, _) = source_in(project, data)?;
                say(json!({ "filters": project.filters(id).iter().enumerate().map(|(at, f)| filter(at, f)).collect::<Vec<_>>() }))
            }
            "GetSourceFilter" | "SetSourceFilterEnabled" => {
                let (id, _) = source_in(project, data)?;
                let name = need(data, "filterName", Value::as_str)?;
                let (at, one) = project.filters(id).iter().enumerate().find(|(_, f)| f.name == name).ok_or_else(|| wrong(code::NOT_FOUND, "There is no such filter."))?;
                if request == "GetSourceFilter" {
                    return say(filter(at, one));
                }
                let on = need(data, "filterEnabled", Value::as_bool)?;
                self.project.filters_mut(id).into_iter().for_each(|all| all[at].on = on);
                say(Value::Null)
            }
            _ => Err(unknown(request)),
        }
    }

    fn answer_input(&mut self, request: &str, data: &Value) -> Answer {
        let say = |value| Ok(Reply::Now(value));
        let real = || self.project.inputs.iter().filter(|i| !i.source.has_layers());
        match request {
            "GetInputKindList" => return say(json!({ "inputKinds": KINDS })),
            "GetInputList" => {
                let wanted = data["inputKind"].as_str();
                let all: Vec<Value> = real().map(|i| (i, kind(&i.source))).filter(|(_, kind)| wanted.is_none_or(|w| w == *kind)).map(|(i, kind)| with(input_name(i), json!({ "inputKind": kind, "unversionedInputKind": kind, "inputKindCaps": 0 }))).collect();
                return say(json!({ "inputs": all }));
            }
            "GetSpecialInputs" => {
                let named = |desktop: bool| real().filter(|i| i.global && matches!(i.source, Source::Desktop { .. }) == desktop).map(|i| i.name.clone()).collect::<Vec<_>>();
                let (desktop, mic) = (named(true), named(false));
                return say(json!({ "desktop1": desktop.first(), "desktop2": desktop.get(1), "mic1": mic.first(), "mic2": mic.get(1), "mic3": mic.get(2), "mic4": mic.get(3) }));
            }
            _ => {}
        }
        if !REQUESTS.contains(&request) {
            return Err(unknown(request));
        }
        let id = real().find(|i| meant(data, "input", i.id, &i.name)).map(|i| i.id).ok_or_else(|| nobody(data, "input"))?;
        if request == "OpenInputPropertiesDialog" {
            self.open_properties(id);
            return say(Value::Null);
        }
        if request == "OpenInputFiltersDialog" {
            self.open_filters(id);
            return say(Value::Null);
        }
        if request.contains("Media") {
            return self.answer_media(request, data, id);
        }
        let input = self.project.input_mut(id).filter(|i| i.source.is_heard()).ok_or_else(|| wrong(code::KIND, "This source has no sound."))?;
        match request {
            "GetInputMute" => return say(json!({ "inputMuted": input.muted })),
            "SetInputMute" => input.muted = need(data, "inputMuted", Value::as_bool)?,
            "ToggleInputMute" => {
                input.muted = !input.muted;
                return say(json!({ "inputMuted": input.muted }));
            }
            "GetInputVolume" => return say(volume(input)),
            "SetInputVolume" => {
                let new = if data["inputVolumeMul"].is_null() { 10f64.powf(between(data, "inputVolumeDb", -100.0, 26.0)? / 20.0) } else { between(data, "inputVolumeMul", 0.0, 20.0)? };
                input.volume = if new <= 1e-5 { 0.0 } else { (new as f32).min(LOUDEST) };
            }
            "GetInputAudioMonitorType" => return say(json!({ "monitorType": monitor(input) })),
            "SetInputAudioMonitorType" => {
                let wanted = need(data, "monitorType", Value::as_str)?;
                input.audio.monitor = MONITORS.iter().find(|(_, name)| *name == wanted).ok_or_else(|| wrong(code::WRONG, "There is no such monitorType."))?.0;
            }
            "GetInputAudioBalance" => return say(json!({ "inputAudioBalance": input.audio.balance })),
            "SetInputAudioBalance" => input.audio.balance = between(data, "inputAudioBalance", 0.0, 1.0)? as f32,
            "GetInputAudioSyncOffset" => return say(json!({ "inputAudioSyncOffset": input.audio.offset })),
            "SetInputAudioSyncOffset" => input.audio.offset = between(data, "inputAudioSyncOffset", umbercast_core::project::EARLIEST.into(), umbercast_core::project::LATEST.into())? as i32,
            _ => return Err(unknown(request)),
        }
        say(Value::Null)
    }

    fn answer_media(&mut self, request: &str, data: &Value, id: Id) -> Answer {
        let live = self.played(id).ok_or_else(|| wrong(code::KIND, "Nothing is played by this source."))?;
        let status = live.player().map(|p| p.status()).unwrap_or_default();
        let order = match request {
            "GetMediaInputStatus" => {
                let state = match status.phase {
                    Deck::Ready | Deck::Stopped => "STOPPED",
                    Deck::Playing => "PLAYING",
                    Deck::Paused => "PAUSED",
                    Deck::Ended => "ENDED",
                };
                let long = (status.long > 0).then_some(status.long / MILLI);
                return Ok(Reply::Now(json!({ "mediaState": format!("OBS_MEDIA_STATE_{state}"), "mediaDuration": long, "mediaCursor": long.map(|_| status.at / MILLI) })));
            }
            "SetMediaInputCursor" => Order::Seek(between(data, "mediaCursor", 0.0, 1e12)? as i64 * MILLI),
            "OffsetMediaInputCursor" => Order::Seek((status.at + between(data, "mediaCursorOffset", -1e12, 1e12)? as i64 * MILLI).max(0)),
            _ => match need(data, "mediaAction", Value::as_str)?.strip_prefix("OBS_WEBSOCKET_MEDIA_INPUT_ACTION_") {
                Some("PLAY") => Order::Play,
                Some("PAUSE") => Order::Pause,
                Some("STOP") => Order::Stop,
                Some("RESTART") => Order::Restart,
                Some("NEXT") => Order::Next,
                Some("PREVIOUS") => Order::Previous,
                _ => return Err(wrong(code::WRONG, "There is no such mediaAction.")),
            },
        };
        self.command(id, order);
        Ok(Reply::Now(Value::Null))
    }

    fn answer_studio(&mut self, request: &str, data: &Value) -> Answer {
        let say = |value| Ok(Reply::Now(value));
        let project = &mut self.project;
        match request {
            "GetStudioModeEnabled" => return say(json!({ "studioModeEnabled": self.prefs.studio.on })),
            "SetStudioModeEnabled" => {
                let on = need(data, "studioModeEnabled", Value::as_bool)?;
                if on != self.prefs.studio.on {
                    self.set_studio(on);
                }
            }
            "GetTransitionKindList" => {
                let mut all: Vec<&str> = [Way::Cut, Way::Fade].iter().chain(&Way::others()).map(kind_of).collect();
                all.dedup();
                return say(json!({ "transitionKinds": all }));
            }
            "GetSceneTransitionList" => {
                let mine = chosen(project).map(transition_full).unwrap_or_default();
                let all: Vec<Value> = project.transitions.iter().map(transition_full).collect();
                return say(json!({ "currentSceneTransitionName": mine["transitionName"], "currentSceneTransitionUuid": mine["transitionUuid"], "currentSceneTransitionKind": mine["transitionKind"], "transitions": all }));
            }
            "GetCurrentSceneTransition" => {
                let timed = chosen(project).is_some_and(|t| t.way.is_timed()).then_some(project.transition.millis);
                return say(with(chosen(project).map(transition_full).unwrap_or_default(), json!({ "transitionDuration": timed, "transitionSettings": null })));
            }
            "SetCurrentSceneTransition" => {
                let name = need(data, "transitionName", Value::as_str)?;
                project.transition.transition = project.transitions.iter().find(|t| t.name == name).ok_or_else(|| wrong(code::NOT_FOUND, "There is no such transition."))?.id;
            }
            "SetCurrentSceneTransitionDuration" => project.transition.millis = between(data, "transitionDuration", SHORTEST.into(), LONGEST.into())? as u32,
            "GetCurrentSceneTransitionCursor" => return say(json!({ "transitionCursor": self.program.passing.as_ref().map_or(1.0, |p| p.pace.along(now())) })),
            "GetSceneSceneTransitionOverride" => {
                let id = scene_in(project, data)?;
                let own = project.scenes.iter().find(|s| s.id == id).and_then(|s| s.transition);
                let name = own.and_then(|own| project.transitions.iter().find(|t| t.id == own.transition)).map(|t| t.name.as_str());
                return say(json!({ "transitionName": name, "transitionDuration": own.map(|own| own.millis) }));
            }
            "TriggerStudioModeTransition" | "SetTBarPosition" if !self.prefs.studio.on => return Err(wrong(code::NO_STUDIO, "The Studio Mode is off.")),
            "TriggerStudioModeTransition" => self.take(),
            "SetTBarPosition" => self.move_bar(between(data, "position", 0.0, 1.0)? as f32, data["release"].as_bool().unwrap_or(true)),
            _ => return Err(unknown(request)),
        }
        say(Value::Null)
    }

    fn answer_output(&mut self, request: &str, _: &Value) -> Answer {
        let say = |value| Ok(Reply::Now(value));
        let (recording, live, replay, camera) = (self.recording.is_some(), self.broadcast.is_some(), self.replay.is_some(), self.camera_on());
        let done = |done: Result<(), Wrong>| done.map(|()| Reply::Now(Value::Null));
        let (is_on, is_off) = ("It is on already.", "It is off.");
        match request {
            "GetStreamStatus" => {
                let (long, all) = self.broadcast.as_ref().map_or_else(Default::default, |b| (b.since.elapsed(), b.channels.iter().map(|c| c.status.lock().unwrap().clone()).collect::<Vec<_>>()));
                let sum = |of: fn(&Status) -> u64| all.iter().map(of).sum::<u64>();
                say(json!({
                    "outputActive": live,
                    "outputReconnecting": all.iter().any(|s| s.phase == Phase::Again),
                    "outputTimecode": timecode(long),
                    "outputDuration": long.as_millis() as u64,
                    "outputCongestion": self.congestion(),
                    "outputBytes": sum(|s| s.bytes),
                    "outputSkippedFrames": sum(|s| s.lost),
                    "outputTotalFrames": sum(|s| s.sent + s.lost),
                }))
            }
            "ToggleStream" => {
                self.ask_act(if live { Act::StopStream } else { Act::StartStream }, code::FAILED, "")?;
                say(json!({ "outputActive": !live }))
            }
            "StartStream" => done(self.ask_act(Act::StartStream, code::RUNNING, is_on)),
            "StopStream" => done(self.ask_act(Act::StopStream, code::NOT_RUNNING, is_off)),
            "GetRecordStatus" => {
                let status = self.recording.as_ref().map(|r| r.status.lock().unwrap().clone()).unwrap_or_default();
                let long = status.long();
                say(json!({ "outputActive": recording, "outputPaused": status.paused.is_some(), "outputTimecode": timecode(long), "outputDuration": long.as_millis() as u64, "outputBytes": status.bytes }))
            }
            "ToggleRecord" => {
                self.ask_act(if recording { Act::StopRecording } else { Act::StartRecording }, code::FAILED, "It is just being saved.")?;
                say(json!({ "outputActive": !recording }))
            }
            "StartRecord" => done(self.ask_act(Act::StartRecording, code::RUNNING, is_on)),
            "StopRecord" => {
                let file = self.recording.as_ref().map(|r| r.file().display().to_string());
                self.ask_act(Act::StopRecording, code::NOT_RUNNING, is_off)?;
                say(json!({ "outputPath": file }))
            }
            "ToggleRecordPause" | "PauseRecord" | "ResumeRecord" | "SplitRecordFile" | "CreateRecordChapter" if !recording => Err(wrong(code::NOT_RUNNING, "Nothing is recorded.")),
            "ToggleRecordPause" => done(self.ask_act(if self.can(Act::Unpause) { Act::Unpause } else { Act::Pause }, code::NOT_READY, "It has not begun yet.")),
            "PauseRecord" => done(self.ask_act(Act::Pause, code::PAUSED, "It is paused already.")),
            "ResumeRecord" => done(self.ask_act(Act::Unpause, code::NOT_PAUSED, "It is not paused.")),
            "SplitRecordFile" => done(self.ask_act(Act::SplitFile, code::PAUSED, "It is paused.")),
            // Umbercast numbers them: they have no names of their own.
            "CreateRecordChapter" => done(self.ask_act(Act::AddChapter, code::FAILED, "This kind of file has no chapters, or it is paused.")),
            "GetReplayBufferStatus" => say(json!({ "outputActive": replay })),
            "ToggleReplayBuffer" | "StartReplayBuffer" if !self.settings.replay.on => Err(wrong(code::STATE, "The replay buffer is not enabled in the settings.")),
            "ToggleReplayBuffer" => {
                self.ask_act(if replay { Act::StopReplay } else { Act::StartReplay }, code::FAILED, "")?;
                say(json!({ "outputActive": !replay }))
            }
            "StartReplayBuffer" => done(self.ask_act(Act::StartReplay, code::RUNNING, is_on)),
            "StopReplayBuffer" => done(self.ask_act(Act::StopReplay, code::NOT_RUNNING, is_off)),
            "SaveReplayBuffer" => done(self.ask_act(Act::SaveReplay, code::NOT_RUNNING, is_off)),
            "GetLastReplayBufferReplay" if !replay => Err(wrong(code::NOT_RUNNING, is_off)),
            "GetLastReplayBufferReplay" => say(json!({ "savedReplayPath": self.remote.replay.as_ref().map_or(String::new(), |p| p.display().to_string()) })),
            "GetVirtualCamStatus" => say(json!({ "outputActive": camera })),
            "ToggleVirtualCam" => {
                self.ask_act(if camera { Act::StopCamera } else { Act::StartCamera }, code::FAILED, "")?;
                say(json!({ "outputActive": !camera }))
            }
            "StartVirtualCam" => done(self.ask_act(Act::StartCamera, code::RUNNING, is_on)),
            "StopVirtualCam" => done(self.ask_act(Act::StopCamera, code::NOT_RUNNING, is_off)),
            _ => Err(unknown(request)),
        }
    }

    pub(super) fn open_remote(&mut self) {
        let was = &self.prefs.remote;
        let password = secret::open(&was.sealed).unwrap_or_else(new_password);
        self.dialogs.remote = Some(Serving { on: was.on, port: was.port, password, seen: false });
    }

    pub(super) fn remote_dialog(&mut self, ui: &mut Ui) {
        let Some(mut serving) = self.dialogs.remote.take() else { return };
        let mut answer = None;
        let count = self.remote.server.as_ref().map(Server::count);
        let good = serving.password.trim().len() >= 6;
        let escape = modal(ui, "WebSocket Server Settings", 480.0, |ui| {
            ui.label(quiet("Lets programs on this computer control Umbercast, such as those for a Stream Deck. They speak the same language as with OBS. Nobody else in your network can reach it, and it never gives away stream keys."));
            ui.add_space(6.0);
            ui.checkbox(&mut serving.on, "Enable WebSocket server");
            field(ui, "Server Port", |ui| ui.add(DragValue::new(&mut serving.port).range(1024..=65535).speed(1.0)));
            field(ui, "Server Password", |ui| {
                let wide = ui.available_width() - 70.0;
                let typed = ui.add(TextEdit::singleline(&mut serving.password).password(!serving.seen).desired_width(wide).char_limit(100));
                if ui.button(if serving.seen { "Hide" } else { "Show" }).clicked() {
                    serving.seen = !serving.seen;
                }
                look::forget(ui, &typed);
                typed
            });
            ui.horizontal(|ui| {
                if ui.button("Generate Password").clicked() {
                    serving.password = new_password();
                }
                if ui.button("Copy Password").clicked() {
                    desk::copy_secret(&serving.password);
                }
            });
            if !good {
                ui.label(egui::RichText::new("The password needs at least 6 characters.").color(look::tone().warn));
            }
            ui.add_space(4.0);
            ui.label(quiet(match count {
                Some(1) => "It is on. One program is connected.".to_owned(),
                Some(n) => format!("It is on. {n} programs are connected."),
                None => format!("It is off. Programs find it at the address 127.0.0.1 and the port {}. {KEEPER} encrypts the password.", serving.port),
            }));
            answer = answers(ui, good, &["OK", "Cancel"]);
        });
        match answer {
            Some(0) => {
                let Some(sealed) = secret::seal(serving.password.trim()) else {
                    self.notice(format!("The password cannot be saved: {KEEPER} cannot encrypt it."));
                    return;
                };
                let new = crate::settings::Remote { on: serving.on, port: serving.port, sealed };
                let same = (new.on, new.port) == (self.prefs.remote.on, self.prefs.remote.port) && secret::open(&self.prefs.remote.sealed).as_deref() == Some(serving.password.trim());
                // Those that are there stay, if nothing is different.
                if !same || new.on != self.remote.server.is_some() {
                    self.prefs.remote = new;
                    self.start_server();
                }
            }
            None if !escape => self.dialogs.remote = Some(serving),
            _ => {}
        }
    }

    /// The last words to all programs.
    pub(super) fn leave_programs(&self) {
        self.remote.server.iter().for_each(|s| s.tell("ExitStarted", group::GENERAL, &json!({})));
    }
}

fn unknown(request: &str) -> Wrong {
    wrong(code::UNKNOWN, format!("Umbercast does not do {request}."))
}

/// One that nobody guesses, and that can be typed.
fn new_password() -> String {
    const LETTERS: &[u8] = b"abcdefghijkmnopqrstuvwxyzACDEFGHJKLMNPQRSTUVWXYZ2345679";
    random().iter().take(20).map(|b| char::from(LETTERS[usize::from(*b) % LETTERS.len()])).collect()
}
