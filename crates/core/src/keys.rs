//! Hotkeys: which keys do what, also while another program is in front.

use serde::{Deserialize, Serialize};

use crate::project::Id;

/// The keys that are held with another one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Held {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Held {
    fn all(self) -> [bool; 4] {
        [self.ctrl, self.alt, self.shift, self.win]
    }

    fn count(self) -> usize {
        self.all().into_iter().filter(|h| *h).count()
    }

    fn is_in(self, held: Self) -> bool {
        self.all().into_iter().zip(held.all()).all(|(wanted, there)| there || !wanted)
    }
}

/// Keys that are pressed together.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Combo {
    /// Windows' number for it. The buttons of the mouse have one too.
    pub key: u16,
    #[serde(flatten)]
    pub held: Held,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    StartStream,
    StopStream,
    AddDelay,
    DropDelay,
    HideAll,
    ShowAll,
    StartRecording,
    StopRecording,
    Pause,
    Unpause,
    SplitFile,
    AddChapter,
    StartReplay,
    StopReplay,
    SaveReplay,
    StartCamera,
    StopCamera,
    StartStudioMode,
    StopStudioMode,
    Transition,
    Screenshot,
    ScreenshotSource,
    ResetStats,
    /// One of the quick transitions.
    Quick(Id),
    Scene(Id),
    /// A source in a scene.
    Show(Id),
    Hide(Id),
    Mute(Id),
    Unmute(Id),
    /// As long as it is held.
    PushToMute(Id),
    PushToTalk(Id),
    /// Of what is played from files.
    Play(Id),
    Halt(Id),
    Restart(Id),
    End(Id),
    Next(Id),
    Previous(Id),
    /// The window in front is the game that is shown.
    Grab(Id),
    LetGo(Id),
}

impl Act {
    /// Those that belong to no scene and no source.
    pub const GENERAL: [Self; 23] = [
        Self::StartStream,
        Self::StopStream,
        Self::AddDelay,
        Self::DropDelay,
        Self::HideAll,
        Self::ShowAll,
        Self::StartRecording,
        Self::StopRecording,
        Self::Pause,
        Self::Unpause,
        Self::SplitFile,
        Self::AddChapter,
        Self::StartReplay,
        Self::StopReplay,
        Self::SaveReplay,
        Self::StartCamera,
        Self::StopCamera,
        Self::StartStudioMode,
        Self::StopStudioMode,
        Self::Transition,
        Self::Screenshot,
        Self::ScreenshotSource,
        Self::ResetStats,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::StartStream => "Start Streaming",
            Self::StopStream => "Stop Streaming",
            Self::AddDelay => "Add Stream Delay",
            Self::DropDelay => "Back to Live",
            Self::HideAll => "Hide Everything",
            Self::ShowAll => "Show Everything",
            Self::StartRecording => "Start Recording",
            Self::StopRecording => "Stop Recording",
            Self::Pause => "Pause Recording",
            Self::Unpause => "Unpause Recording",
            Self::SplitFile => "Split Recording File",
            Self::AddChapter => "Add Chapter Marker",
            Self::StartReplay => "Start Replay Buffer",
            Self::StopReplay => "Stop Replay Buffer",
            Self::SaveReplay => "Save Replay",
            Self::StartCamera => "Start Virtual Camera",
            Self::StopCamera => "Stop Virtual Camera",
            Self::StartStudioMode => "Enable Studio Mode",
            Self::StopStudioMode => "Disable Studio Mode",
            Self::Transition => "Transition",
            Self::Screenshot => "Screenshot Output",
            Self::ScreenshotSource => "Screenshot Selected Source",
            Self::ResetStats => "Reset Stats",
            Self::Quick(_) => "Quick Transition",
            Self::Scene(_) => "Switch to Scene",
            Self::Show(_) => "Show",
            Self::Hide(_) => "Hide",
            Self::Mute(_) => "Mute",
            Self::Unmute(_) => "Unmute",
            Self::PushToMute(_) => "Push-to-mute",
            Self::PushToTalk(_) => "Push-to-talk",
            Self::Play(_) => "Play",
            Self::Halt(_) => "Pause",
            Self::Restart(_) => "Restart",
            Self::End(_) => "Stop",
            Self::Next(_) => "Next",
            Self::Previous(_) => "Previous",
            Self::Grab(_) => "Capture foreground window",
            Self::LetGo(_) => "Deactivate capture",
        }
    }

    /// What of a scene, a source or a transition it is for.
    pub fn of(self) -> Option<Id> {
        match self {
            Self::Quick(id) | Self::Scene(id) | Self::Show(id) | Self::Hide(id) | Self::Mute(id) | Self::Unmute(id) | Self::PushToMute(id) | Self::PushToTalk(id) => Some(id),
            Self::Play(id) | Self::Halt(id) | Self::Restart(id) | Self::End(id) | Self::Next(id) | Self::Previous(id) | Self::Grab(id) | Self::LetGo(id) => Some(id),
            _ => None,
        }
    }

    /// What takes it back. One key can do both, in turns.
    fn opposite(self) -> Option<Self> {
        Some(match self {
            Self::StartStream => Self::StopStream,
            Self::StopStream => Self::StartStream,
            Self::AddDelay => Self::DropDelay,
            Self::DropDelay => Self::AddDelay,
            Self::HideAll => Self::ShowAll,
            Self::ShowAll => Self::HideAll,
            Self::StartRecording => Self::StopRecording,
            Self::StopRecording => Self::StartRecording,
            Self::Pause => Self::Unpause,
            Self::Unpause => Self::Pause,
            Self::StartReplay => Self::StopReplay,
            Self::StopReplay => Self::StartReplay,
            Self::StartCamera => Self::StopCamera,
            Self::StopCamera => Self::StartCamera,
            Self::StartStudioMode => Self::StopStudioMode,
            Self::StopStudioMode => Self::StartStudioMode,
            Self::Show(id) => Self::Hide(id),
            Self::Hide(id) => Self::Show(id),
            Self::Mute(id) => Self::Unmute(id),
            Self::Unmute(id) => Self::Mute(id),
            Self::Play(id) => Self::Halt(id),
            Self::Halt(id) => Self::Play(id),
            Self::Grab(id) => Self::LetGo(id),
            Self::LetGo(id) => Self::Grab(id),
            _ => return None,
        })
    }
}

/// One thing that keys do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Hotkey {
    pub act: Act,
    pub combo: Combo,
}

/// What it does that `key` is pressed while others are `held`. More of them may be held, as in a game,
/// unless there is something else that wants just these.
pub fn pressed<'a>(all: impl Iterator<Item = &'a Hotkey>, key: u16, held: Held) -> Vec<Act> {
    let fit: Vec<&Hotkey> = all.filter(|h| h.combo.key == key && h.combo.held.is_in(held)).collect();
    let most = fit.iter().map(|h| h.combo.held.count()).max();
    fit.iter().filter(|h| Some(h.combo.held.count()) == most).map(|h| h.act).collect()
}

/// What else has the same keys, and was probably not meant to.
pub fn clash(all: &[Hotkey], one: &Hotkey) -> Option<Act> {
    all.iter().find(|h| h.combo == one.combo && h.act != one.act && Some(h.act) != one.act.opposite()).map(|h| h.act)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_what_wants_most_of_them() {
        let (ctrl, shift) = (Held { ctrl: true, ..Held::default() }, Held { shift: true, ..Held::default() });
        let both = Held { shift: true, ..ctrl };
        let hot = |act, key, held| Hotkey { act, combo: Combo { key, held } };
        let all = [hot(Act::StartStream, 1, ctrl), hot(Act::StopStream, 1, ctrl), hot(Act::Transition, 1, both), hot(Act::PushToTalk(5), 2, Held::default())];
        let press = |key, held| pressed(all.iter(), key, held);
        assert_eq!(press(1, ctrl), [Act::StartStream, Act::StopStream], "one key for both");
        assert_eq!(press(1, both), [Act::Transition]);
        assert!(press(1, shift).is_empty() && press(3, ctrl).is_empty());
        assert_eq!(press(2, shift), [Act::PushToTalk(5)], "also while running");
        assert_eq!(clash(&all, &all[0]), None, "one key in turns");
        let delay = [hot(Act::AddDelay, 1, ctrl), hot(Act::DropDelay, 1, ctrl)];
        assert_eq!([0, 1].map(|n| clash(&delay, &delay[n])), [None, None]);
        let more = [hot(Act::Mute(1), 3, ctrl), hot(Act::Unmute(1), 3, ctrl), hot(Act::Mute(2), 3, ctrl), hot(Act::Mute(3), 3, shift)];
        assert_eq!([0, 1, 2, 3].map(|n| clash(&more, &more[n])), [Some(Act::Mute(2)), Some(Act::Mute(2)), Some(Act::Mute(1)), None]);
    }

    #[test]
    fn a_hotkey_is_saved_as_text() {
        let hot = Hotkey { act: Act::Scene(3), combo: Combo { key: 0x70, held: Held { ctrl: true, ..Held::default() } } };
        let text = serde_json::to_string(&hot).unwrap();
        assert_eq!(text, r#"{"act":{"scene":3},"combo":{"key":112,"ctrl":true,"alt":false,"shift":false,"win":false}}"#);
        assert_eq!(serde_json::from_str::<Hotkey>(&text).unwrap(), hot);
        assert_eq!(serde_json::from_str::<Combo>(r#"{"key":7}"#).unwrap(), Combo { key: 7, held: Held::default() });
    }
}
