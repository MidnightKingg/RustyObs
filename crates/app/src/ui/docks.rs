//! The panels: the parts of the window around the picture. Each can be moved, sized, hidden, put behind another
//! one as a tab, or float. And the bar with the buttons, which is somewhere between them.

use std::collections::HashMap;

use egui::{Align2, Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::deck::Tool;
use super::{Desk, context_menu};
use crate::look::{self, Icon, tone};

const TITLE: f32 = 30.0;
/// The least that a panel and that the picture get.
const LEAST: f32 = 80.0;
const PREVIEW: f32 = 160.0;
/// How high the bar is.
pub(super) const BAR: f32 = 46.0;
/// The window that small drawings of layouts are of.
pub(super) const USUAL: Rect = Rect { min: Pos2::ZERO, max: Pos2 { x: 1280.0, y: 760.0 } };

/// Between two panels.
pub(super) fn gap() -> f32 {
    (8.0 * tone().space).round()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Scenes,
    Sources,
    Mixer,
    Platforms,
    Transitions,
    Chat,
    Activity,
    Stats,
    /// A web page of the user's, by its number.
    Page(u32),
}

impl Dock {
    pub const ALL: [Self; 8] = [Self::Scenes, Self::Sources, Self::Mixer, Self::Platforms, Self::Transitions, Self::Chat, Self::Activity, Self::Stats];

    pub fn name(self) -> &'static str {
        match self {
            Self::Scenes => "Scenes",
            Self::Sources => "Sources",
            Self::Mixer => "Sound",
            Self::Platforms => "Platforms",
            Self::Transitions => "Transitions",
            Self::Chat => "Chat",
            Self::Activity => "Activity",
            Self::Stats => "Stats",
            Self::Page(_) => "Browser",
        }
    }

    /// Where it is until it is moved.
    fn usual(self) -> Place {
        let (area, share, shown, tab) = match self {
            Self::Scenes => (Area::Left, 1.0, true, 0),
            Self::Sources => (Area::Right, 1.4, true, 0),
            Self::Mixer => (Area::Bottom, 2.0, true, 0),
            Self::Platforms => (Area::Right, 1.0, true, 1),
            Self::Transitions => (Area::Right, 1.0, true, 1),
            Self::Chat | Self::Activity => (Area::Right, 1.4, false, 2),
            Self::Stats => (Area::Bottom, 1.0, false, 0),
            Self::Page(_) => (Area::Right, 1.0, true, 0),
        };
        Place { dock: self, area, share, shown, tab, front: false, float: usual_float() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    Left,
    Right,
    Top,
    Bottom,
    /// Over the picture, wherever the user puts it.
    Float,
}

impl Area {
    pub const ALL: [(Self, &str); 5] = [(Self::Left, "Left"), (Self::Right, "Right"), (Self::Top, "Top"), (Self::Bottom, "Bottom"), (Self::Float, "Floating")];

    /// Whether what is in it stands beside each other.
    fn across(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Place {
    pub dock: Dock,
    pub area: Area,
    /// How much of its area it takes, beside the others there.
    pub share: f32,
    pub shown: bool,
    /// Those with the same number in an area are behind each other, as tabs. 0 is one that is alone.
    #[serde(default)]
    pub tab: u32,
    /// Of those, the one that is seen.
    #[serde(default)]
    pub front: bool,
    /// Where it floats: how far to the right and down, from 0 to 1, and how large it is.
    #[serde(default = "usual_float")]
    pub float: [f32; 4],
}

fn usual_float() -> [f32; 4] {
    [0.5, 0.5, 280.0, 260.0]
}

/// A web page in a panel. Its address is encrypted, as that of a source is.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Web {
    pub id: u32,
    pub name: String,
    pub sealed: String,
}

/// Where the bar with the buttons is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    #[default]
    Below,
    Above,
    Top,
    Bottom,
    Hidden,
}

impl Spot {
    pub const ALL: [(Self, &str); 5] = [(Self::Below, "Under the picture"), (Self::Above, "Over the picture"), (Self::Top, "Along the top"), (Self::Bottom, "Along the bottom"), (Self::Hidden, "Hidden")];
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// What it was called when it was chosen.
    pub name: String,
    /// In the order they have in their areas.
    #[serde(deserialize_with = "known")]
    pub places: Vec<Place>,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    /// How much of an upright window the panels of the sides have, from 0 to 1. Nothing for what the picture leaves.
    pub lower: Option<f32>,
    pub locked: bool,
    /// Those at the sides reach from the top to the bottom.
    pub tall: bool,
    /// What floats is hardly seen while the mouse is elsewhere.
    pub fade: bool,
    pub bar: Spot,
    /// What the bar has, from left to right.
    #[serde(deserialize_with = "known")]
    pub tools: Vec<Tool>,
    pub pages: Vec<Web>,
}

/// Leaves out what this version does not know.
fn known<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(from: D) -> Result<Vec<T>, D::Error> {
    let all = Vec::<serde_json::Value>::deserialize(from)?;
    Ok(all.into_iter().filter_map(|one| serde_json::from_value(one).ok()).collect())
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            name: "Deck".into(),
            places: Dock::ALL.map(Dock::usual).to_vec(),
            left: 216.0,
            right: 276.0,
            top: 200.0,
            bottom: 210.0,
            lower: None,
            locked: false,
            tall: true,
            fade: false,
            bar: Spot::Below,
            tools: Tool::USUAL.to_vec(),
            pages: Vec::new(),
        }
    }
}

/// What the mouse can take hold of to size something.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Edge {
    /// Between an area and the picture.
    Side,
    /// Above what is at the sides, in an upright window.
    Lower,
    Between(Dock, Dock),
}

/// Panels that are behind each other. Most are one alone.
#[derive(Clone, PartialEq, Debug)]
struct Stack {
    docks: Vec<Dock>,
    front: Dock,
    area: Area,
    rect: Rect,
}

/// Where everything is in the window.
pub(super) struct Split {
    pub middle: Rect,
    pub bar: Option<Rect>,
    stacks: Vec<Stack>,
    edges: Vec<(Edge, Area, Rect)>,
}

/// Where a panel goes that is let go of.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Drop {
    /// Before the one with this number there.
    At(Area, usize),
    /// Behind another one.
    With(Dock),
    Float,
}

/// Everything is on its way from where it was to where it belongs.
#[derive(Default)]
pub(super) struct Slide {
    order: Vec<(Vec<Dock>, Area)>,
    bar: Option<Spot>,
    from: HashMap<Option<Dock>, Rect>,
    /// As it was drawn the last time: panels by what they are, and the bar as nothing.
    now: HashMap<Option<Dock>, Rect>,
    /// Where the picture was, and is now.
    middle: Option<(Rect, Rect)>,
    begun: f64,
}

impl Layout {
    /// Those that come with the program.
    pub fn ready() -> [Self; 3] {
        let place = |layout: &mut Self, dock: Dock, area: Area, float: [f32; 4]| {
            layout.put(dock, area, usize::MAX);
            layout.places.iter_mut().filter(|p| p.dock == dock).for_each(|p| p.float = float);
        };
        let mut strip = Self { name: "Strip".into(), bottom: 172.0, right: 290.0, bar: Spot::Bottom, ..Self::default() };
        place(&mut strip, Dock::Scenes, Area::Bottom, usual_float());
        place(&mut strip, Dock::Mixer, Area::Right, usual_float());
        let mut focus = Self { name: "Focus".into(), fade: true, bar: Spot::Bottom, ..Self::default() };
        for (dock, float) in [(Dock::Scenes, [0.02, 0.9, 620.0, 150.0]), (Dock::Sources, [0.985, 0.03, 260.0, 230.0]), (Dock::Mixer, [0.015, 0.03, 300.0, 230.0]), (Dock::Platforms, [0.985, 0.9, 260.0, 170.0])] {
            place(&mut focus, dock, Area::Float, float);
        }
        focus.join(Dock::Transitions, Dock::Platforms);
        focus.show(Dock::Platforms);
        [Self::default(), strip, focus]
    }

    /// Makes what was edited by hand, or comes from another version, right.
    pub fn mended(mut self) -> Self {
        let mut seen = std::collections::HashSet::new();
        self.pages.retain(|p| seen.insert(Dock::Page(p.id)));
        let all = self.all();
        seen.clear();
        self.places.retain(|p| all.contains(&p.dock) && seen.insert(p.dock));
        self.places.extend(all.into_iter().filter(|d| !seen.contains(d)).map(Dock::usual));
        for place in &mut self.places {
            place.share = if place.share.is_finite() { place.share.clamp(0.05, 20.0) } else { 1.0 };
            for (n, value) in place.float.iter_mut().enumerate() {
                let (least, most) = if n < 2 { (0.0, 1.0) } else { (LEAST, 4000.0) };
                *value = if value.is_finite() { value.clamp(least, most) } else { usual_float()[n] };
            }
        }
        for size in [&mut self.left, &mut self.right, &mut self.top, &mut self.bottom] {
            *size = if size.is_finite() { size.clamp(LEAST, 4000.0) } else { 240.0 };
        }
        self.lower = self.lower.filter(|l| l.is_finite()).map(|l| l.clamp(0.1, 0.9));
        let mut tools = std::collections::HashSet::new();
        self.tools.retain(|t| tools.insert(*t));
        self
    }

    /// Adds a page of the user's, whose panel is not shown yet.
    pub fn add_page(&mut self, name: &str, sealed: String) {
        let id = self.pages.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        self.pages.push(Web { id, name: if name.is_empty() { "Browser".into() } else { name.into() }, sealed });
        self.places.push(Place { shown: false, ..Dock::Page(id).usual() });
    }

    /// Every panel there is, shown or not.
    pub fn all(&self) -> Vec<Dock> {
        Dock::ALL.into_iter().chain(self.pages.iter().map(|p| Dock::Page(p.id))).collect()
    }

    pub fn name(&self, dock: Dock) -> String {
        let page = self.pages.iter().find(|p| dock == Dock::Page(p.id));
        page.map_or(dock.name(), |p| &p.name).to_owned()
    }

    /// Everything as in another layout. The user's own pages stay, and what they opened besides stays open.
    pub fn wear(&mut self, other: &Self) {
        let extra = |dock: Dock| matches!(dock, Dock::Chat | Dock::Activity | Dock::Stats | Dock::Page(_));
        let open: Vec<Dock> = self.places.iter().filter(|p| p.shown && extra(p.dock)).map(|p| p.dock).collect();
        *self = Self { pages: std::mem::take(&mut self.pages), ..other.clone() }.mended();
        self.places.iter_mut().filter(|p| extra(p.dock)).for_each(|p| p.shown |= open.contains(&p.dock));
    }

    pub fn place_mut(&mut self, dock: Dock) -> Option<&mut Place> {
        self.places.iter_mut().find(|p| p.dock == dock)
    }

    /// Shows a panel, before those that are at the same place.
    pub fn show(&mut self, dock: Dock) {
        let Some((area, tab)) = self.place_mut(dock).map(|p| { p.shown = true; (p.area, p.tab) }) else { return };
        for place in self.places.iter_mut().filter(|p| p.area == area && p.tab == tab && tab != 0) {
            place.front = place.dock == dock;
        }
    }

    fn size_mut(&mut self, area: Area) -> &mut f32 {
        match area {
            Area::Left => &mut self.left,
            Area::Right => &mut self.right,
            Area::Top => &mut self.top,
            Area::Bottom | Area::Float => &mut self.bottom,
        }
    }

    /// What is shown in an area, with what is behind each other together.
    fn within(&self, area: Area) -> Vec<Vec<&Place>> {
        let mut all: Vec<Vec<&Place>> = Vec::new();
        for place in self.places.iter().filter(|p| p.shown && p.area == area) {
            match all.iter_mut().find(|s| place.tab != 0 && s[0].tab == place.tab) {
                Some(stack) => stack.push(place),
                None => all.push(vec![place]),
            }
        }
        all
    }

    /// Where panels can float: what is always there at an edge stays free.
    fn free(&self, whole: Rect) -> Rect {
        match self.bar {
            Spot::Top => whole.with_min_y(whole.top() + BAR + gap()),
            Spot::Bottom => whole.with_max_y(whole.bottom() - BAR - gap()),
            _ => whole,
        }
    }

    /// In an upright window there is no room beside the picture: what is at the sides is below it. Returns where.
    fn below(&self, all: Rect) -> Option<Rect> {
        if all.height() < all.width() * 1.15 || [Area::Left, Area::Right].iter().all(|a| self.within(*a).is_empty()) {
            return None;
        }
        let own = |area: Area, size: f32| if self.within(area).is_empty() { 0.0 } else { size + gap() };
        // The picture is as wide as the window, with the line about the chosen source.
        let high = all.width() * 9.0 / 16.0 + 48.0 + own(Area::Top, self.top) + own(Area::Bottom, self.bottom) + if self.free(all) == all && self.bar != Spot::Hidden { BAR + gap() } else { 0.0 };
        let lower = self.lower.map_or(all.height() - high, |part| all.height() * part).clamp((2.0 * LEAST).min(all.height() / 2.0), (all.height() - PREVIEW - BAR).max(all.height() / 2.0));
        Some(all.with_min_y(all.bottom() - lower + gap()))
    }

    pub(super) fn split(&self, whole: Rect) -> Split {
        let gap = gap();
        let mut out = Split { middle: whole, bar: None, stacks: Vec::new(), edges: Vec::new() };
        let cut = |rest: &mut Rect, below: bool| {
            let at = if below { rest.bottom() - BAR } else { rest.top() + BAR };
            let bar = if below { rest.with_min_y(at) } else { rest.with_max_y(at) };
            *rest = if below { rest.with_max_y(at - gap) } else { rest.with_min_y(at + gap) };
            Some(bar)
        };
        if matches!(self.bar, Spot::Top | Spot::Bottom) {
            out.bar = cut(&mut out.middle, self.bar == Spot::Bottom);
        }
        let below = self.below(out.middle);
        if let Some(below) = below {
            out.middle.max.y = below.top() - gap;
            out.edges.push((Edge::Lower, Area::Bottom, out.middle.with_min_y(out.middle.bottom()).with_max_y(below.top())));
        }
        let stack = |places: &[&Place], area: Area, rect: Rect| Stack { docks: places.iter().map(|p| p.dock).collect(), front: places.iter().find(|p| p.front).unwrap_or(&places[0]).dock, area, rect };
        let order = if self.tall { [Area::Left, Area::Right, Area::Top, Area::Bottom] } else { [Area::Top, Area::Bottom, Area::Left, Area::Right] };
        for area in order {
            let stacks = self.within(area);
            if stacks.is_empty() {
                continue;
            }
            let rest = out.middle;
            let across = area.across();
            let room = if across { rest.height() } else { rest.width() };
            // In a small window, the picture keeps about half of it.
            let picture = if across { (whole.height() * 0.5).clamp(PREVIEW, 240.0) + if matches!(self.bar, Spot::Below | Spot::Above) { BAR + gap } else { 0.0 } } else { (whole.width() * 0.4).clamp(PREVIEW, 420.0) };
            let size = |wanted: f32| wanted.min(room - picture - gap).max(LEAST.min(room / 2.0));
            let (mine, edge) = match (area, below) {
                (Area::Left | Area::Right, Some(below)) => {
                    let other = if area == Area::Left { Area::Right } else { Area::Left };
                    // Beside each other, as wide as they are at the sides of other windows.
                    let part = if self.within(other).is_empty() { 1.0 } else { self.left / (self.left + self.right) };
                    let x = below.left() + (below.width() - gap) * part;
                    let mine = if part == 1.0 { below } else if area == Area::Left { below.with_max_x(x) } else { below.with_min_x(x + gap) };
                    (mine, Rect::NOTHING)
                }
                (Area::Left, _) => {
                    let x = rest.left() + size(self.left);
                    out.middle.min.x = x + gap;
                    (rest.with_max_x(x), rest.with_min_x(x).with_max_x(x + gap))
                }
                (Area::Right, _) => {
                    let x = rest.right() - size(self.right);
                    out.middle.max.x = x - gap;
                    (rest.with_min_x(x), rest.with_min_x(x - gap).with_max_x(x))
                }
                (Area::Top, _) => {
                    let y = rest.top() + size(self.top);
                    out.middle.min.y = y + gap;
                    (rest.with_max_y(y), rest.with_min_y(y).with_max_y(y + gap))
                }
                (Area::Bottom | Area::Float, _) => {
                    let y = rest.bottom() - size(self.bottom);
                    out.middle.max.y = y - gap;
                    (rest.with_min_y(y), rest.with_min_y(y - gap).with_max_y(y))
                }
            };
            if edge != Rect::NOTHING {
                out.edges.push((Edge::Side, area, edge));
            }
            let (from, long) = if across { (mine.left(), mine.width()) } else { (mine.top(), mine.height()) };
            let free = long - gap * (stacks.len() - 1) as f32;
            let total: f32 = stacks.iter().map(|s| s[0].share).sum();
            let part = |from: f32, to: f32| if across { mine.with_min_x(from).with_max_x(to) } else { mine.with_min_y(from).with_max_y(to) };
            let mut at = from;
            for (n, places) in stacks.iter().enumerate() {
                let end = at + free * places[0].share / total;
                out.stacks.push(stack(places, area, part(at, end)));
                if let Some(next) = stacks.get(n + 1) {
                    out.edges.push((Edge::Between(places[0].dock, next[0].dock), area, part(end, end + gap)));
                }
                at = end + gap;
            }
        }
        if matches!(self.bar, Spot::Below | Spot::Above) {
            out.bar = cut(&mut out.middle, self.bar == Spot::Below);
        }
        for places in self.within(Area::Float) {
            let ([x, y, w, h], free) = (places[0].float, self.free(whole));
            let size = vec2(w, h).min(free.size());
            out.stacks.push(stack(&places, Area::Float, Rect::from_min_size(free.min + (free.size() - size) * vec2(x, y), size)));
        }
        out
    }

    /// Moves an edge to where the mouse is.
    fn pull(&mut self, edge: Edge, area: Area, whole: Rect, to: Pos2) {
        let split = self.split(whole);
        match edge {
            Edge::Lower => {
                let all = self.free(whole);
                self.lower = Some(((all.bottom() - to.y) / all.height()).clamp(0.1, 0.9));
            }
            Edge::Side => {
                let outer = split.stacks.iter().find(|s| s.area == area).map_or(whole, |s| s.rect);
                *self.size_mut(area) = match area {
                    Area::Left => to.x - outer.left(),
                    Area::Right => outer.right() - to.x,
                    Area::Top => to.y - outer.top(),
                    Area::Bottom | Area::Float => outer.bottom() - to.y,
                }
                .max(LEAST);
            }
            Edge::Between(one, two) => {
                let stack = |dock: Dock| split.stacks.iter().find(|s| s.docks.contains(&dock));
                let (Some(first), Some(second)) = (stack(one), stack(two)) else { return };
                let (from, end, at) = if area.across() { (first.rect.left(), second.rect.right(), to.x) } else { (first.rect.top(), second.rect.bottom(), to.y) };
                let long = end - from - gap();
                let along = ((at - from) / long).clamp((LEAST / long).min(0.5), 1.0 - (LEAST / long).min(0.5));
                let share = |layout: &Self, dock: Dock| layout.places.iter().find(|p| p.dock == dock).map_or(1.0, |p| p.share);
                let both = share(self, one) + share(self, two);
                for (stack, share) in [(first, both * along), (second, both * (1.0 - along))] {
                    self.places.iter_mut().filter(|p| stack.docks.contains(&p.dock)).for_each(|p| p.share = share);
                }
            }
        }
    }

    /// Puts a panel before the `at`th of `area`, counted without itself.
    pub fn put(&mut self, dock: Dock, area: Area, at: usize) {
        let Some(from) = self.places.iter().position(|p| p.dock == dock) else { return };
        let mut place = self.places.remove(from);
        let stacks = self.within(area);
        let shares: f32 = stacks.iter().map(|s| s[0].share).sum();
        let alone = place.area == area && place.tab == 0;
        place.share = if alone { place.share } else if stacks.is_empty() { 1.0 } else { shares / stacks.len() as f32 };
        let next = stacks.get(at).map(|s| s[0].dock);
        (place.area, place.shown, place.tab, place.front) = (area, true, 0, false);
        let to = next.and_then(|next| self.places.iter().position(|p| p.dock == next)).unwrap_or(self.places.len());
        self.places.insert(to, place);
    }

    /// Puts a panel behind another one, and in front of it at first.
    pub fn join(&mut self, dock: Dock, with: Dock) {
        let new = self.places.iter().map(|p| p.tab).max().unwrap_or(0) + 1;
        let Some(other) = self.place_mut(with).filter(|_| dock != with) else { return };
        if other.tab == 0 {
            other.tab = new;
        }
        let other = other.clone();
        self.places.retain(|p| p.dock != dock);
        let last = self.places.iter().rposition(|p| p.area == other.area && p.tab == other.tab).unwrap_or(0);
        self.places.insert(last + 1, Place { dock, shown: true, ..other });
        self.show(dock);
    }

    /// Lets what floats be at `rect`.
    fn float_at(&mut self, docks: &[Dock], whole: Rect, rect: Rect) {
        let whole = self.free(whole);
        let size = rect.size().max(vec2(160.0, 100.0)).min(whole.size());
        let along = |from: f32, room: f32| if room < 1.0 { 0.0 } else { (from / room).clamp(0.0, 1.0) };
        let free = whole.size() - size;
        let float = [along(rect.left() - whole.left(), free.x), along(rect.top() - whole.top(), free.y), size.x, size.y];
        self.places.iter_mut().filter(|p| docks.contains(&p.dock)).for_each(|p| p.float = float);
    }

    fn drop(&mut self, dock: Dock, to: Drop, whole: Rect, at: Pos2) {
        match to {
            Drop::At(area, before) => self.put(dock, area, before),
            Drop::With(other) => self.join(dock, other),
            Drop::Float => {
                self.put(dock, Area::Float, usize::MAX);
                let [_, _, w, h] = self.places.iter().find(|p| p.dock == dock).map_or(usual_float(), |p| p.float);
                self.float_at(&[dock], whole, Rect::from_min_size(at - vec2(40.0, TITLE / 2.0), vec2(w, h)));
            }
        }
    }
}

impl Split {
    /// Where panels are, for a drawing of it.
    pub(super) fn stacks(&self) -> impl Iterator<Item = (Area, Rect)> {
        self.stacks.iter().map(|s| (s.area, s.rect))
    }

    /// Where `dock` would go if it was let go at `at`, and what to show for it.
    fn drop_at(&self, dock: Dock, at: Pos2) -> Option<(Drop, Rect)> {
        let floats = self.stacks.iter().any(|s| s.area == Area::Float && s.docks.contains(&dock));
        let mut before = HashMap::new();
        for stack in &self.stacks {
            let alone = stack.docks == [dock];
            let n = before.entry(stack.area).or_insert(0);
            // One that floats and is moved is below the mouse itself.
            if stack.rect.contains(at) && !(floats && stack.docks.contains(&dock)) {
                if alone {
                    return None;
                }
                let (rect, across) = (stack.rect, stack.area.across());
                let along = if across { (at.x - rect.left()) / rect.width() } else { (at.y - rect.top()) / rect.height() };
                let on_title = at.y < rect.top() + TITLE;
                let other = stack.docks.iter().find(|d| **d != dock).copied().unwrap_or(dock);
                if stack.area == Area::Float || on_title || (0.3..0.7).contains(&along) {
                    return (!stack.docks.contains(&dock)).then_some((Drop::With(other), rect));
                }
                let (first, second) = if across { rect.split_left_right_at_fraction(0.5) } else { rect.split_top_bottom_at_fraction(0.5) };
                return Some(if along < 0.5 { (Drop::At(stack.area, *n), first) } else { (Drop::At(stack.area, *n + 1), second) });
            }
            if !alone {
                *n += 1;
            }
        }
        let m = self.middle;
        // What floats is moved about over the picture: only close to its edge it leaves it.
        let near = if floats { vec2(28.0, 28.0) } else { m.size() / 4.0 };
        let sides = [(Area::Left, m.with_max_x(m.left() + near.x)), (Area::Right, m.with_min_x(m.right() - near.x)), (Area::Top, m.with_max_y(m.top() + near.y)), (Area::Bottom, m.with_min_y(m.bottom() - near.y))];
        let side = sides.into_iter().find(|(_, r)| r.contains(at)).map(|(area, r)| (Drop::At(area, usize::MAX), r));
        side.or_else(|| (!floats && m.contains(at)).then(|| (Drop::Float, Rect::from_center_size(at, vec2(280.0, 200.0)).intersect(m))))
    }
}

impl Slide {
    /// Where things are now on their way, and how far that is, from 0 to 1.
    fn follow(&mut self, ui: &Ui, split: &mut Split, spot: Spot) -> f32 {
        let (time, now) = (ui.ctx().global_style().animation_time * 1.6, ui.input(|i| i.time));
        let order: Vec<_> = split.stacks.iter().map(|s| (s.docks.clone(), s.area)).collect();
        if order != self.order || self.bar != Some(spot) {
            // Not at first: then everything is where it belongs.
            let first = self.bar.is_none();
            (self.order, self.bar) = (order, Some(spot));
            self.from.clone_from(&self.now);
            self.middle = self.middle.map(|(_, now)| (now, now));
            self.begun = if first { f64::NEG_INFINITY } else { now };
        }
        let along = if time > 0.0 { ((now - self.begun) / f64::from(time)).clamp(0.0, 1.0) as f32 } else { 1.0 };
        let eased = egui::emath::easing::cubic_out(along);
        if along < 1.0 {
            let at = |from: Option<&Rect>, to: Rect| from.map_or(to.translate(vec2(0.0, 16.0 * (1.0 - eased))), |from| from.lerp_towards(&to, eased));
            split.stacks.iter_mut().for_each(|s| s.rect = at(self.from.get(&Some(s.docks[0])), s.rect));
            split.bar = split.bar.map(|bar| at(self.from.get(&None), bar));
            split.middle = self.middle.map_or(split.middle, |(from, _)| from.lerp_towards(&split.middle, eased));
            split.edges.clear();
            ui.ctx().request_repaint();
        }
        self.now.clear();
        self.now.extend(split.stacks.iter().flat_map(|s| s.docks.iter().map(|d| (Some(*d), s.rect))));
        self.now.extend(split.bar.map(|bar| (None, bar)));
        self.middle = Some((self.middle.map_or(split.middle, |(from, _)| from), split.middle));
        eased
    }

    fn is_new(&self, stack: &Stack) -> bool {
        !self.from.contains_key(&Some(stack.docks[0]))
    }
}

impl Desk {
    /// The picture and everything around it.
    pub(super) fn docks(&mut self, ui: &mut Ui) {
        let whole = ui.available_rect_before_wrap();
        let mut split = self.prefs.layout.split(whole);
        let along = self.slide.follow(ui, &mut split, self.prefs.layout.bar);
        self.page_rooms.clear();
        ui.scope_builder(egui::UiBuilder::new().id_salt("preview").max_rect(split.middle), |ui| self.preview(ui));
        if let Some(bar) = split.bar {
            ui.scope_builder(egui::UiBuilder::new().id_salt("deck").max_rect(bar), |ui| self.control_bar(ui, bar));
        }
        let mut moving = None;
        // How well what floats is seen.
        let near = !self.prefs.layout.fade || ui.input(|i| i.pointer.has_pointer()) || ui.memory(|m| m.focused().is_some());
        let seen = egui::lerp(0.25..=1.0, look::eased(ui.ctx(), Id::unique("floats"), near));
        for stack in &split.stacks {
            let seen = if self.slide.is_new(stack) { along } else { 1.0 } * if stack.area == Area::Float { seen } else { 1.0 };
            let moved = if stack.area == Area::Float {
                let area = egui::Area::new(Id::unique(("float", stack.docks[0]))).fixed_pos(stack.rect.min).constrain(false).fade_in(false);
                area.show(ui.ctx(), |ui| {
                    ui.set_opacity(seen);
                    ui.painter().add(ui.visuals().window_shadow.as_shape(stack.rect, look::panel_corners()));
                    // Nothing goes through it to the picture.
                    ui.allocate_rect(stack.rect, Sense::click_and_drag());
                    let moved = self.stack(ui, stack, whole);
                    self.size_float(ui, stack, whole);
                    moved
                })
                .inner
            } else {
                ui.scope_builder(egui::UiBuilder::new().id_salt(stack.docks[0]).max_rect(stack.rect), |ui| {
                    ui.set_opacity(seen);
                    self.stack(ui, stack, whole)
                })
                .inner
            };
            moving = moving.or(moved);
        }
        if !self.prefs.layout.locked {
            for (edge, area, rect) in &split.edges {
                let across = area.across() == matches!(edge, Edge::Between(..));
                let response = ui.interact(*rect, Id::unique(("edge", area, edge)), Sense::drag());
                let response = response.on_hover_and_drag_cursor(if across { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
                let warm = look::eased(ui.ctx(), response.id, response.hovered() || response.dragged());
                if warm > 0.0 {
                    let line = if across { Rect::from_center_size(rect.center(), vec2(3.0, rect.height() * (0.4 + 0.6 * warm))) } else { Rect::from_center_size(rect.center(), vec2(rect.width() * (0.4 + 0.6 * warm), 3.0)) };
                    ui.painter().rect_filled(line, CornerRadius::same(1), tone().line.gamma_multiply(warm));
                }
                if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                    self.prefs.layout.pull(*edge, *area, whole, at);
                }
            }
        }
        if let (Some(dock), Some(at)) = (moving, ui.input(|i| i.pointer.latest_pos())) {
            // They would be over what shows where it goes.
            self.page_rooms.clear();
            self.show_drop(ui, dock, split.drop_at(dock, at), whole, at);
        }
    }

    /// Shows where a panel goes, and puts it there when it is let go of.
    fn show_drop(&mut self, ui: &Ui, dock: Dock, to: Option<(Drop, Rect)>, whole: Rect, at: Pos2) {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("moving")));
        if let Some((_, rect)) = to {
            let side = |n: u8, to: f32| look::glide(ui.ctx(), Id::unique(("drop", n)), to);
            let rect = Rect::from_min_max(pos2(side(0, rect.left()), side(1, rect.top())), pos2(side(2, rect.right()), side(3, rect.bottom())));
            painter.rect(rect, look::panel_corners(), tone().line.gamma_multiply(0.2), Stroke::new(2.0, tone().line), StrokeKind::Inside);
        }
        let what = match to {
            Some((Drop::With(_), _)) => ": as a tab",
            Some((Drop::Float, _)) => ": floating",
            _ => "",
        };
        let words = painter.layout_no_wrap(format!("{}{what}", self.prefs.layout.name(dock)), look::strong(13.0), tone().text);
        let label = Rect::from_min_size(at + vec2(14.0, 14.0), words.size() + vec2(20.0, 10.0));
        painter.rect(label, look::corners(), tone().raised, Stroke::new(1.0, tone().hover), StrokeKind::Inside);
        painter.galley(label.min + vec2(10.0, 5.0), words, tone().text);
        if ui.input(|i| i.pointer.any_released())
            && let Some((to, _)) = to
        {
            self.prefs.layout.drop(dock, to, whole, at);
        }
    }

    /// The corner with which one that floats is sized.
    fn size_float(&mut self, ui: &Ui, stack: &Stack, whole: Rect) {
        if self.prefs.layout.locked {
            return;
        }
        let corner = Rect::from_min_max(stack.rect.max - vec2(16.0, 16.0), stack.rect.max);
        let response = ui.interact(corner, Id::unique(("size", stack.docks[0])), Sense::drag()).on_hover_and_drag_cursor(CursorIcon::ResizeNwSe);
        let ink = tone().dim.gamma_multiply(0.4 + 0.6 * look::eased(ui.ctx(), response.id, response.hovered() || response.dragged()));
        for far in [5.0, 9.0] {
            ui.painter().line_segment([corner.max - vec2(far, 4.0), corner.max - vec2(4.0, far)], Stroke::new(1.5, ink));
        }
        if response.dragged() {
            self.prefs.layout.float_at(&stack.docks, whole, Rect::from_min_max(stack.rect.min, stack.rect.max + response.drag_delta()));
        }
    }

    /// Draws panels that are behind each other, and says which one is being moved.
    fn stack(&mut self, ui: &mut Ui, stack: &Stack, whole: Rect) -> Option<Dock> {
        let (rect, locked, many) = (stack.rect, self.prefs.layout.locked, stack.docks.len() > 1);
        ui.painter().rect_filled(rect, look::panel_corners(), tone().panel);
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        let bar = rect.with_max_y(rect.top() + TITLE);
        let sense = if locked { Sense::click() } else { Sense::click_and_drag() };
        let mut moving = None;
        let mut moved = |desk: &mut Self, dock: Dock, response: &Response, at: Rect| {
            if (response.dragged() || response.drag_stopped()) && !locked {
                moving = Some(dock);
                if stack.area == Area::Float && at == bar {
                    desk.prefs.layout.float_at(&stack.docks, whole, rect.translate(response.drag_delta()));
                }
            }
        };
        let title = ui.interact(bar, Id::unique(("title", stack.docks[0])), sense);
        if !many {
            title.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, self.prefs.layout.name(stack.front)));
        }
        moved(self, stack.front, &title, bar);
        context_menu(ui, &title).show(|ui| self.place_menu(ui, stack.front));
        let mut left = bar.left() + 4.0;
        let names: Vec<(Dock, String)> = stack.docks.iter().map(|d| (*d, self.prefs.layout.name(*d))).collect();
        let most = (bar.width() - 8.0) / names.len() as f32;
        for (dock, name) in &names {
            let front = *dock == stack.front;
            let words = ui.painter().layout_no_wrap(name.clone(), look::strong(13.0), Color32::WHITE).size().x;
            // There is room for the cross behind the name, so that nothing moves when it shows up.
            let tab = Rect::from_min_size(pos2(left, bar.top()), vec2((words + 28.0).min(most), TITLE));
            left = tab.right();
            let over = ui.rect_contains_pointer(tab);
            let mut warm = 1.0;
            if many {
                let response = ui.interact(tab, Id::unique(("tab", dock)), sense);
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, front, name));
                warm = look::eased(ui.ctx(), response.id, front || response.hovered());
                if response.clicked() || response.gained_focus() {
                    self.prefs.layout.show(*dock);
                }
                let line = look::eased(ui.ctx(), response.id.with("front"), front);
                let below = Rect::from_center_size(pos2(tab.left() + 8.0 + words.min(tab.width() - 28.0) / 2.0, tab.bottom() - 2.0), vec2(words.min(tab.width() - 28.0) * line, 2.0));
                ui.painter().rect_filled(below, CornerRadius::same(1), tone().line);
                moved(self, *dock, &response, tab);
                context_menu(ui, &response).show(|ui| self.place_menu(ui, *dock));
            }
            look::short_text(ui.painter(), pos2(tab.left() + 8.0, bar.center().y), tab.width() - 26.0, name, look::strong(13.0), tone().dim.lerp_to_gamma(tone().text, warm));
            if over && !locked {
                let close = Rect::from_center_size(pos2(tab.right() - 10.0, bar.center().y), vec2(18.0, 18.0));
                let hide = ui.interact(close, Id::unique(("hide", dock)), Sense::click());
                hide.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Hide {name}")));
                look::icon(ui.painter(), close, Icon::Close, if hide.hovered() { tone().text } else { tone().dim });
                if hide.on_hover_text("Hide. It comes back with the menu Panels.").clicked() {
                    self.prefs.layout.place_mut(*dock).into_iter().for_each(|p| p.shown = false);
                }
            }
        }
        self.head = bar.with_min_x(left).with_max_x(bar.right() - 5.0);
        let side = 8.0;
        let body = Rect::from_min_max(pos2(rect.left() + side, bar.bottom()), rect.max - vec2(side, side));
        // What was behind comes to the front.
        let shown = look::arrived(ui.ctx(), Id::unique(("seen", stack.front)));
        ui.scope_builder(egui::UiBuilder::new().id_salt(stack.front).max_rect(body), |ui| {
            ui.multiply_opacity(shown);
            match stack.front {
                Dock::Scenes => self.scenes(ui),
                Dock::Sources => self.sources(ui),
                Dock::Mixer => self.mixer(ui),
                Dock::Platforms => self.platforms(ui),
                Dock::Transitions => self.transitions(ui),
                Dock::Chat => self.chat_dock(ui),
                Dock::Activity => self.activity_dock(ui),
                Dock::Stats => self.stats(ui),
                Dock::Page(id) => self.page_dock(ui, id),
            }
        });
        moving
    }

    /// Where a panel goes, for those who do not pull it there.
    pub(super) fn place_menu(&mut self, ui: &mut Ui, dock: Dock) {
        let layout = &mut self.prefs.layout;
        let now = layout.places.iter().find(|p| p.dock == dock).map(|p| (p.area, p.tab));
        for (area, name) in Area::ALL {
            if ui.radio(now.is_some_and(|(a, _)| a == area), name).clicked() {
                layout.put(dock, area, usize::MAX);
            }
        }
        ui.separator();
        ui.menu_button("As a Tab With", |ui| {
            for other in layout.all().into_iter().filter(|d| *d != dock) {
                let shown = layout.places.iter().any(|p| p.dock == other && p.shown);
                if shown && ui.button(layout.name(other)).clicked() {
                    layout.join(dock, other);
                }
            }
        });
        ui.separator();
        if ui.button("Hide").clicked() {
            layout.place_mut(dock).into_iter().for_each(|p| p.shown = false);
        }
    }

    /// The room of a list, and that of its buttons: beside the name of the panel, or below the list if that is too
    /// narrow for so many.
    pub(super) fn beside_title(&self, ui: &Ui, count: usize) -> (Rect, Rect) {
        let wide = count as f32 * 26.0;
        if self.head.width() < wide {
            return with_tools(ui);
        }
        (ui.available_rect_before_wrap(), self.head.with_min_x(self.head.right() - wide))
    }
}

/// The room of a list, and below it that of its buttons.
pub(super) fn with_tools(ui: &Ui) -> (Rect, Rect) {
    let room = ui.available_rect_before_wrap();
    let y = (room.bottom() - 28.0).max(room.top());
    (room.with_max_y(y - 4.0), room.with_min_y(y))
}

/// Says where something would be if there was nothing in a list yet.
pub(super) fn hint(ui: &Ui, rect: Rect, text: &str) {
    let mut job = egui::text::LayoutJob::simple(text.into(), look::plain(12.0), tone().dim, rect.width() - 16.0);
    job.halign = egui::Align::Center;
    // In a low panel it ends with dots, and is never cut through.
    job.wrap.max_rows = (rect.height() / 17.0).max(1.0) as usize;
    let galley = ui.painter().layout_job(job);
    let at = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).center_top();
    ui.painter().with_clip_rect(rect).galley(at, galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docks(layout: &Layout, area: Area) -> Vec<Vec<Dock>> {
        layout.within(area).iter().map(|s| s.iter().map(|p| p.dock).collect()).collect()
    }

    fn rect(split: &Split, dock: Dock) -> Rect {
        split.stacks.iter().find(|s| s.docks.contains(&dock)).unwrap().rect
    }

    #[test]
    fn nothing_overlaps_and_all_is_used() {
        for (n, mut layout) in Layout::ready().into_iter().chain([Layout::default(), Layout::default()]).enumerate() {
            layout.tall = n != 4;
            layout.put(Dock::Stats, Area::Top, 0);
            layout.put(Dock::Sources, Area::Left, usize::MAX);
            layout.bar = Spot::ALL[n].0;
            let split = layout.split(USUAL);
            let still = || split.stacks.iter().filter(|s| s.area != Area::Float).map(|s| s.rect);
            let mut all: Vec<Rect> = still().chain(split.edges.iter().map(|e| e.2)).chain(split.bar).collect();
            all.push(split.middle);
            let area: f32 = all.iter().map(|r| r.area()).sum();
            // The room beside the bar belongs to nobody.
            let beside = split.bar.map_or(0.0, |b| b.width() * gap());
            assert!((area + beside - USUAL.area()).abs() < 10.0, "{n}: {area}");
            for (n, one) in all.iter().enumerate() {
                assert!(one.is_positive() && all[n + 1..].iter().all(|two| one.intersect(*two).area() < 1.0 || !one.intersect(*two).is_positive()));
            }
            assert!(split.stacks.iter().all(|s| USUAL.expand(0.1).contains_rect(s.rect)));
        }
    }

    #[test]
    fn an_edge_follows_the_mouse_and_leaves_room() {
        let mut layout = Layout { bar: Spot::Bottom, ..Layout::default() };
        layout.pull(Edge::Side, Area::Bottom, USUAL, pos2(300.0, 460.0));
        assert!((layout.split(USUAL).middle.bottom() - (460.0 - gap())).abs() < 1.0);
        layout.pull(Edge::Side, Area::Bottom, USUAL, pos2(300.0, -500.0));
        assert!(layout.split(USUAL).middle.height() >= PREVIEW - 1.0);
        let edge = Edge::Between(Dock::Sources, Dock::Platforms);
        layout.pull(edge, Area::Right, USUAL, pos2(1200.0, 200.0));
        assert!((rect(&layout.split(USUAL), Dock::Sources).bottom() - 200.0).abs() < 5.0);
        layout.pull(edge, Area::Right, USUAL, pos2(1200.0, -200.0));
        assert!(rect(&layout.split(USUAL), Dock::Sources).height() >= LEAST - 1.0);
        // What is behind it has the same size, whichever is left of them.
        layout.place_mut(Dock::Platforms).unwrap().shown = false;
        assert!(rect(&layout.split(USUAL), Dock::Sources).height() < LEAST + 1.0);
    }

    #[test]
    fn a_panel_goes_where_it_is_let_go_of() {
        let mut layout = Layout::default();
        let split = layout.split(USUAL);
        let sources = rect(&split, Dock::Sources);
        assert_eq!(split.drop_at(Dock::Sources, sources.center()), None, "it is there already");
        assert_eq!(split.drop_at(Dock::Mixer, sources.center_top() + vec2(0.0, TITLE + 5.0)).map(|d| d.0), Some(Drop::At(Area::Right, 0)));
        assert_eq!(split.drop_at(Dock::Mixer, sources.center_bottom() - vec2(0.0, 5.0)).map(|d| d.0), Some(Drop::At(Area::Right, 1)));
        assert_eq!(split.drop_at(Dock::Mixer, sources.center()).map(|d| d.0), Some(Drop::With(Dock::Sources)));
        assert_eq!(split.drop_at(Dock::Mixer, split.middle.center()).map(|d| d.0), Some(Drop::Float));
        layout.drop(Dock::Mixer, Drop::At(Area::Right, 1), USUAL, Pos2::ZERO);
        assert_eq!(docks(&layout, Area::Right), [vec![Dock::Sources], vec![Dock::Mixer], vec![Dock::Platforms, Dock::Transitions]]);
        assert!(docks(&layout, Area::Bottom).is_empty());
        let split = layout.split(USUAL);
        let to = split.drop_at(Dock::Mixer, split.middle.center_top() + vec2(0.0, 9.0)).unwrap().0;
        layout.drop(Dock::Mixer, to, USUAL, Pos2::ZERO);
        assert_eq!(docks(&layout, Area::Top), [[Dock::Mixer]]);
    }

    #[test]
    fn panels_are_tabs_of_each_other_and_alone_again() {
        let mut layout = Layout::default();
        let front = |layout: &Layout, dock: Dock| layout.split(USUAL).stacks.iter().find(|s| s.docks.contains(&dock)).unwrap().front;
        assert_eq!(front(&layout, Dock::Transitions), Dock::Platforms);
        layout.show(Dock::Transitions);
        assert_eq!(front(&layout, Dock::Platforms), Dock::Transitions);
        layout.join(Dock::Mixer, Dock::Sources);
        assert_eq!((docks(&layout, Area::Right)[0].clone(), front(&layout, Dock::Sources)), (vec![Dock::Sources, Dock::Mixer], Dock::Mixer));
        // The one in front is hidden: another one is seen.
        layout.place_mut(Dock::Mixer).unwrap().shown = false;
        assert_eq!(front(&layout, Dock::Sources), Dock::Sources);
        layout.show(Dock::Mixer);
        layout.put(Dock::Mixer, Area::Bottom, 0);
        assert_eq!((docks(&layout, Area::Right).len(), docks(&layout, Area::Bottom)), (2, vec![vec![Dock::Mixer]]));
    }

    #[test]
    fn an_upright_window_has_the_picture_above_and_the_panels_below() {
        // An upright 1100x3840 display at 150 %, a usual one on its side, and a small one.
        for size in [vec2(733.0, 2480.0), vec2(1080.0, 1850.0), vec2(480.0, 800.0)] {
            let whole = Rect::from_min_size(pos2(8.0, 40.0), size);
            for mut layout in Layout::ready() {
                let split = layout.split(whole);
                assert!(split.middle.width() == size.x && split.middle.height() >= PREVIEW - 1.0, "{} {size:?}: {:?}", layout.name, split.middle);
                let all: Vec<Rect> = split.stacks.iter().filter(|s| s.area != Area::Float).map(|s| s.rect).chain(split.bar).chain([split.middle]).collect();
                for (n, one) in all.iter().enumerate() {
                    assert!(whole.expand(0.1).contains_rect(*one) && one.width() > 60.0 && one.height() > 30.0, "{} {size:?}: {one:?}", layout.name);
                    assert!(all[..n].iter().all(|other| !other.shrink(0.1).intersects(*one)), "{} {size:?}: {one:?} is over another", layout.name);
                }
                if let Some((edge, area, at)) = split.edges.iter().find(|(e, ..)| *e == Edge::Lower) {
                    layout.pull(*edge, *area, whole, at.center() - vec2(0.0, 30.0));
                    assert!(layout.split(whole).middle.height() < split.middle.height() || split.middle.height() <= PREVIEW + 30.0, "{} {size:?}", layout.name);
                }
            }
        }
        let wide = Layout::default().split(USUAL);
        assert!(wide.edges.iter().all(|(e, ..)| *e != Edge::Lower));
    }

    #[test]
    fn what_floats_stays_in_the_window() {
        let mut layout = Layout::default();
        layout.drop(Dock::Sources, Drop::Float, USUAL, pos2(1270.0, 750.0));
        assert!((rect(&layout.split(USUAL), Dock::Sources).max - USUAL.max).length() < 1.0, "as far as it can");
        let small = Rect::from_min_size(pos2(5.0, 5.0), vec2(200.0, 150.0));
        assert!(small.expand(0.1).contains_rect(rect(&layout.split(small), Dock::Sources)));
        layout.float_at(&[Dock::Sources], USUAL, Rect::from_min_size(pos2(100.0, 90.0), vec2(300.0, 200.0)));
        assert!((rect(&layout.split(USUAL), Dock::Sources).min - pos2(100.0, 90.0)).length() < 0.1);
    }

    #[test]
    fn another_layout_leaves_the_pages_and_what_else_is_open() {
        let mut layout = Layout::default();
        layout.add_page("Alerts", String::new());
        layout.show(Dock::Page(1));
        layout.show(Dock::Chat);
        let [_, strip, focus] = Layout::ready();
        layout.wear(&strip);
        assert_eq!((layout.name.as_str(), docks(&layout, Area::Bottom)), ("Strip", vec![vec![Dock::Scenes]]));
        let shown = |layout: &Layout, dock: Dock| layout.places.iter().any(|p| p.dock == dock && p.shown);
        assert!(shown(&layout, Dock::Page(1)) && shown(&layout, Dock::Chat) && !shown(&layout, Dock::Stats));
        layout.wear(&focus);
        assert_eq!((docks(&layout, Area::Float).len(), layout.pages.len()), (4, 1));
    }

    #[test]
    fn a_file_of_another_version_is_made_right() {
        let json = r#"{"places": [{"dock": "controls", "area": "left", "share": 1, "shown": true}, {"dock": "mixer", "area": "left", "share": -3, "shown": true}, {"dock": "mixer", "area": "right", "share": 1, "shown": true}], "left": 1, "tools": ["live", "hologram", "live"]}"#;
        let layout = serde_json::from_str::<Layout>(json).unwrap().mended();
        assert_eq!((layout.places.len(), layout.places[0].dock, layout.places[0].area, layout.left), (Dock::ALL.len(), Dock::Mixer, Area::Left, LEAST));
        assert!(layout.places[0].share > 0.0);
        assert_eq!(layout.tools, [Tool::Live]);
    }

    #[test]
    fn a_page_has_a_panel_for_as_long_as_there_is_one() {
        let json = r#"{"places": [{"dock": {"page": 7}, "area": "left", "share": 1, "shown": true}, {"dock": {"page": 3}, "area": "left", "share": 2, "shown": false}], "pages": [{"id": 3, "name": "Chat", "sealed": ""}, {"id": 3, "name": "Twice", "sealed": ""}, {"id": 4, "name": "New", "sealed": ""}]}"#;
        let layout = serde_json::from_str::<Layout>(json).unwrap().mended();
        assert_eq!((layout.places.len(), layout.pages.len(), layout.places[0].dock, layout.places[0].area), (Dock::ALL.len() + 2, 2, Dock::Page(3), Area::Left));
        assert_eq!((layout.name(Dock::Page(3)), layout.name(Dock::Mixer)), ("Chat".into(), "Sound".into()));
        assert_eq!(serde_json::from_str::<Layout>(&serde_json::to_string(&layout).unwrap()).unwrap(), layout);
    }
}
