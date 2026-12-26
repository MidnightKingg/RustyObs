//! From one scene to the next: what viewers see meanwhile, and what they hear.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::group::Within;
use crate::project::{Id, Input, Project, Scene, Source};

/// Where something moves to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    pub const ALL: [(Self, &'static str); 4] = [(Self::Left, "Left"), (Self::Right, "Right"), (Self::Up, "Up"), (Self::Down, "Down")];

    pub fn direction(self) -> (f32, f32) {
        match self {
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
            Self::Up => (0.0, -1.0),
            Self::Down => (0.0, 1.0),
        }
    }
}

/// Which parts of the picture a luma wipe changes first.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Across,
    Down,
    Slope,
    Circle,
    Clock,
    Doors,
    Blinds,
    Checkers,
    Diamond,
    Burst,
    Dust,
}

impl Shape {
    /// In the order the shader counts them.
    pub const ALL: [(Self, &'static str); 11] = [
        (Self::Across, "Linear Horizontal"),
        (Self::Down, "Linear Vertical"),
        (Self::Slope, "Linear Diagonal"),
        (Self::Circle, "Circle"),
        (Self::Clock, "Clock"),
        (Self::Doors, "Barn Doors"),
        (Self::Blinds, "Blinds"),
        (Self::Checkers, "Checkerboard"),
        (Self::Diamond, "Diamond"),
        (Self::Burst, "Burst"),
        (Self::Dust, "Dissolve"),
    ];
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Way {
    Cut,
    Fade,
    /// The new scene pushes the old one out.
    Slide { to: Side },
    /// The old one moves away from above the new one; `inwards`, the new one moves over the old.
    Swipe { to: Side, inwards: bool },
    /// Through a colour, which is all there is when this part of it has passed.
    Color { rgb: [u8; 3], at: f32 },
    Luma { shape: Shape, soft: f32, invert: bool },
    /// A film is played over it, which decides how long it takes. After `point` milliseconds of it the new
    /// scene is below it. `dip`: the old scene is silent by then, and only then the new one is heard.
    Stinger { file: PathBuf, point: u32, dip: bool },
}

impl Way {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Fade => "Fade",
            Self::Slide { .. } => "Slide",
            Self::Swipe { .. } => "Swipe",
            Self::Color { .. } => "Fade to Color",
            Self::Luma { .. } => "Luma Wipe",
            Self::Stinger { .. } => "Stinger",
        }
    }

    /// Those that can be added: the others are always there, and have nothing to set.
    pub fn others() -> [Self; 5] {
        let stinger = Self::Stinger { file: PathBuf::new(), point: 500, dip: true };
        [Self::Color { rgb: [0; 3], at: 0.5 }, Self::Luma { shape: Shape::Across, soft: 0.03, invert: false }, Self::Slide { to: Side::Left }, Self::Swipe { to: Side::Left, inwards: false }, stinger]
    }

    pub fn usual(&self) -> Self {
        Self::others().into_iter().find(|w| w.label() == self.label()).unwrap_or_else(|| self.clone())
    }

    /// Whether it takes as long as the user sets.
    pub fn is_timed(&self) -> bool {
        !matches!(self, Self::Cut | Self::Stinger { .. })
    }

    pub(crate) fn mend(&mut self) {
        if let Self::Stinger { point, .. } = self {
            *point = (*point).min(LONGEST);
        }
        if let Self::Color { at: part, .. } | Self::Luma { soft: part, .. } = self {
            *part = if part.is_finite() { part.clamp(0.0, 1.0) } else { 0.5 };
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Transition {
    pub id: Id,
    pub name: String,
    pub way: Way,
}

/// A transition, and how many milliseconds it takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Timed {
    pub transition: Id,
    pub millis: u32,
}

/// A button of the Studio Mode.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Quick {
    pub id: Id,
    #[serde(flatten)]
    pub timed: Timed,
    /// To nothing at all instead of to the scene in the preview.
    #[serde(default)]
    pub black: bool,
}

/// How long a transition may take, in milliseconds.
pub const SHORTEST: u32 = 50;
pub const LONGEST: u32 = 20_000;

/// A scene as it is shown, with what it shows. What is edited meanwhile does not change it.
#[derive(Clone, PartialEq, Debug)]
pub struct Shot {
    pub scene: Scene,
    pub inputs: Vec<Input>,
    /// Those that are in it.
    pub scenes: Vec<Scene>,
}

impl Shot {
    /// The scene with this number, or the one that is being edited.
    pub fn of(project: &Project, scene: Id) -> Self {
        let scene = project.scenes.iter().find(|s| s.id == scene).unwrap_or(project.scene()).clone();
        let mut there = std::collections::HashSet::new();
        project.within().each(&scene.layers, &mut |l| there.insert(l.input));
        let inputs: Vec<Input> = project.inputs.iter().filter(|i| there.contains(&i.id)).cloned().collect();
        let scenes = project.scenes.iter().filter(|s| inputs.iter().any(|i| i.source == Source::Scene { scene: s.id })).cloned().collect();
        Self { scene, inputs, scenes }
    }

    pub fn within(&self) -> Within<'_> {
        Within { inputs: &self.inputs, scenes: &self.scenes }
    }

    /// Nothing to see or to hear, except the sounds that are always heard.
    pub fn black() -> Self {
        Self { scene: Scene::new(0, "Black".into()), inputs: Vec::new(), scenes: Vec::new() }
    }

    fn hears(&self, input: &Input) -> f32 {
        let there = input.global || self.within().shows(&self.scene.layers, input.id);
        f32::from(u8::from(there))
    }
}

/// How far a transition is. Times are in whatever unit they are given in.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Pace {
    pub begun: i64,
    pub long: i64,
    /// Not the time decides, but the hand on the T-bar.
    pub hand: Option<f32>,
    /// How far it is when the old scene is silent and the new one begins to be heard. If not set, one gets
    /// louder as the other gets quieter.
    pub dip: Option<f32>,
}

impl Pace {
    /// From 0 to 1.
    pub fn along(&self, time: i64) -> f32 {
        self.hand.unwrap_or_else(|| ((time - self.begun) as f64 / self.long.max(1) as f64) as f32).clamp(0.0, 1.0)
    }

    /// How much is heard at this time of something that is heard this much before and after it.
    pub fn heard(&self, (before, after): (f32, f32), time: i64) -> f32 {
        let along = self.along(time);
        match self.dip {
            Some(dip) if before != after && along < dip => before * (1.0 - along / dip),
            Some(dip) if before != after => after * (along - dip) / (1.0 - dip).max(f32::EPSILON),
            _ => before + (after - before) * along,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Passing {
    pub from: Shot,
    pub way: Way,
    pub pace: Pace,
}

/// What viewers see and hear.
#[derive(Clone, PartialEq, Debug)]
pub struct Program {
    pub on: Shot,
    pub passing: Option<Passing>,
}

impl Program {
    pub fn new(on: Shot) -> Self {
        Self { on, passing: None }
    }

    /// Goes to another shot. One that is still on its way to somewhere jumps there first.
    pub fn go(&mut self, to: Shot, way: Way, pace: Pace) {
        let from = std::mem::replace(&mut self.on, to);
        self.passing = (way != Way::Cut).then_some(Passing { from, way, pace });
    }

    /// The T-bar was moved to here, from 0 to 1. `to` and `way` are for when it was at its beginning before.
    /// Returns whether it has arrived.
    pub fn pull(&mut self, along: f32, to: impl FnOnce() -> (Shot, Way)) -> bool {
        if self.passing.as_ref().is_none_or(|p| p.pace.hand.is_none()) {
            let (to, way) = to();
            // There is nothing to see of a cut before it is done, and a film plays by itself.
            self.go(to, if way.is_timed() { way } else { Way::Fade }, Pace { hand: Some(0.0), ..Pace::default() });
        }
        if let Some(passing) = self.passing.as_mut().filter(|_| along < 1.0) {
            passing.pace.hand = Some(along);
            return false;
        }
        self.passing = None;
        true
    }

    /// Whether the T-bar is somewhere on its way.
    pub fn held(&self) -> Option<f32> {
        self.passing.as_ref()?.pace.hand
    }

    /// The T-bar is back where it began: nothing has happened.
    pub fn back(&mut self) {
        if let Some(passing) = self.passing.take_if(|p| p.pace.hand.is_some()) {
            self.on = passing.from;
        }
    }

    /// Forgets the old scene once it is no longer seen.
    pub fn arrive(&mut self, time: i64) {
        self.passing.take_if(|p| p.pace.along(time) >= 1.0);
    }

    /// How loud an input is heard before and after the transition that runs.
    pub fn heard(&self, input: &Input) -> (f32, f32) {
        let to = self.on.hears(input);
        (self.passing.as_ref().map_or(to, |p| p.from.hears(input)), to)
    }

    fn shots(&self) -> impl Iterator<Item = &Shot> {
        self.passing.iter().map(|p| &p.from).chain([&self.on])
    }

    /// The project, and what viewers still see that is no longer in it.
    pub fn with(&self, project: &Project) -> Project {
        let mut all = project.clone();
        for input in self.shots().flat_map(|s| &s.inputs) {
            if all.input(input.id).is_none() {
                all.inputs.push(input.clone());
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;

    /// Two scenes with a sound each, and one that is always heard.
    fn two() -> (Project, Id, Id) {
        let mut p = Project::new((1920, 1080));
        let sound = || Source::Microphone { device: None };
        p.add_global("Mic/Aux", sound());
        let place = Rect::new(0.0, 0.0, 10.0, 10.0);
        let first = p.current;
        p.add_input(sound(), place);
        let second = p.add_scene();
        p.add_input(sound(), place);
        (p, first, second)
    }

    #[test]
    fn a_transition_has_a_beginning_and_an_end() {
        let (p, first, second) = two();
        let mut program = Program::new(Shot::of(&p, first));
        program.go(Shot::of(&p, second), Way::Fade, Pace { begun: 1000, long: 200, ..Pace::default() });
        let along = |program: &Program, time| program.passing.as_ref().map(|p| p.pace.along(time));
        assert_eq!([900, 1000, 1050, 1200, 5000].map(|t| along(&program, t)), [Some(0.0), Some(0.0), Some(0.25), Some(1.0), Some(1.0)]);
        assert_eq!(p.inputs.iter().map(|i| program.heard(i)).collect::<Vec<_>>(), [(1.0, 1.0), (1.0, 0.0), (0.0, 1.0)]);
        program.arrive(1199);
        assert!(program.passing.is_some());
        program.arrive(1200);
        assert_eq!((program.passing.is_none(), program.on.scene.id), (true, second));
        program.go(Shot::black(), Way::Cut, Pace { begun: 2000, long: 200, ..Pace::default() });
        assert!(program.passing.is_none() && program.on.scene.layers.is_empty());
    }

    #[test]
    fn a_film_over_it_can_have_a_moment_of_silence() {
        let heard = |dip, sides, time| Pace { long: 100, dip, ..Pace::default() }.heard(sides, time);
        assert_eq!([0, 25, 50, 100].map(|t| heard(None, (1.0, 0.0), t)), [1.0, 0.75, 0.5, 0.0]);
        assert_eq!([0, 20, 40, 70, 100].map(|t| heard(Some(0.4), (1.0, 0.0), t)), [1.0, 0.5, 0.0, 0.0, 0.0]);
        let new = [0, 20, 40, 70, 100].map(|t| heard(Some(0.4), (0.0, 1.0), t));
        assert!(new[..3] == [0.0; 3] && (new[3] - 0.5).abs() < 0.001 && new[4] == 1.0, "{new:?}");
        assert_eq!([0, 40, 100].map(|t| heard(Some(0.4), (1.0, 1.0), t)), [1.0; 3], "what is in both scenes goes on");
        assert_eq!([heard(Some(0.0), (1.0, 0.0), 0), heard(Some(1.0), (0.0, 1.0), 100)], [0.0, 0.0]);
        let mut way = Way::Stinger { file: "a.webm".into(), point: u32::MAX, dip: true };
        way.mend();
        assert_eq!(way, Way::Stinger { file: "a.webm".into(), point: LONGEST, dip: true });
    }

    #[test]
    fn what_viewers_see_stays_when_it_is_edited_or_removed() {
        let (mut p, first, second) = two();
        let program = Program::new(Shot::of(&p, first));
        p.remove_scene(first);
        assert_eq!((p.inputs.len(), program.on.scene.id, p.current), (2, first, second));
        let all = program.with(&p);
        assert_eq!((all.inputs.len(), all.scenes.len()), (3, 1));
    }

    #[test]
    fn a_hand_takes_it_there_or_back() {
        let (p, first, second) = two();
        let mut program = Program::new(Shot::of(&p, first));
        let to = || (Shot::of(&p, second), Way::Cut);
        assert!(!program.pull(0.4, to));
        assert_eq!((program.held(), program.on.scene.id), (Some(0.4), second));
        assert!(!program.pull(0.7, || unreachable!()));
        program.arrive(i64::MAX);
        assert_eq!(program.held(), Some(0.7), "time does not matter");
        program.back();
        assert_eq!((program.held(), program.on.scene.id), (None, first));
        assert!(!program.pull(0.4, to) && program.pull(1.0, || unreachable!()));
        assert_eq!((program.passing.is_none(), program.on.scene.id), (true, second));
    }
}
