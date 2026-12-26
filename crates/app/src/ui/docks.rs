//! The docks: the parts of the window beside and below the preview. Each can be moved, sized and hidden.

use egui::{Align2, Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::Desk;
use crate::look::{self, Icon, tone};

const GAP: f32 = 4.0;
const TITLE: f32 = 24.0;
/// The least that a dock and that the preview get.
const LEAST: f32 = 80.0;
const PREVIEW: f32 = 160.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Scenes,
    Sources,
    Mixer,
    Platforms,
    Transitions,
    Controls,
    Chat,
    Activity,
    Stats,
    /// A web page of the user's, by its number.
    Page(u32),
}

impl Dock {
    pub const ALL: [Self; 9] = [Self::Scenes, Self::Sources, Self::Mixer, Self::Platforms, Self::Transitions, Self::Controls, Self::Chat, Self::Activity, Self::Stats];

    pub fn name(self) -> &'static str {
        match self {
            Self::Scenes => "Scenes",
            Self::Sources => "Sources",
            Self::Mixer => "Audio Mixer",
            Self::Platforms => "Platforms",
            Self::Transitions => "Scene Transitions",
            Self::Controls => "Controls",
            Self::Chat => "Chat",
            Self::Activity => "Activity Feed",
            Self::Stats => "Stats",
            Self::Page(_) => "Browser",
        }
    }

    /// Where it is until it is moved.
    fn usual(self) -> Place {
        let (area, share, shown) = match self {
            Self::Scenes => (Area::Bottom, 1.0, true),
            Self::Sources => (Area::Bottom, 1.35, true),
            Self::Mixer => (Area::Bottom, 2.0, true),
            Self::Platforms => (Area::Bottom, 1.05, true),
            Self::Transitions => (Area::Bottom, 0.95, true),
            Self::Controls => (Area::Bottom, 0.95, true),
            Self::Chat => (Area::Right, 2.0, false),
            Self::Activity | Self::Stats => (Area::Right, 1.0, false),
            Self::Page(_) => (Area::Right, 1.0, true),
        };
        Place { dock: self, area, share, shown }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    Left,
    Right,
    Bottom,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Place {
    pub dock: Dock,
    pub area: Area,
    /// How much of its area it takes, beside the others there.
    pub share: f32,
    pub shown: bool,
}

/// A web page in a dock. Its address is encrypted, as that of a source is.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Web {
    pub id: u32,
    pub name: String,
    pub sealed: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// In the order they have in their areas.
    #[serde(deserialize_with = "known")]
    pub places: Vec<Place>,
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
    pub locked: bool,
    /// Those at the sides reach down to the bottom.
    pub tall: bool,
    pub pages: Vec<Web>,
}

/// Leaves out docks that this version does not know.
fn known<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Place>, D::Error> {
    let all = Vec::<serde_json::Value>::deserialize(from)?;
    Ok(all.into_iter().filter_map(|place| serde_json::from_value(place).ok()).collect())
}

impl Default for Layout {
    fn default() -> Self {
        Self { places: Dock::ALL.map(Dock::usual).to_vec(), left: 260.0, right: 280.0, bottom: 236.0, locked: false, tall: false, pages: Vec::new() }
    }
}

/// What the mouse can take hold of to size something.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Edge {
    /// Between an area and the preview.
    Side,
    Between(Dock, Dock),
}

/// Where everything is in the window.
struct Split {
    middle: Rect,
    docks: Vec<(Dock, Area, Rect)>,
    edges: Vec<(Edge, Area, Rect)>,
}

impl Layout {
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
        }
        for size in [&mut self.left, &mut self.right, &mut self.bottom] {
            *size = if size.is_finite() { size.clamp(LEAST, 4000.0) } else { 240.0 };
        }
        self
    }

    /// Adds a page of the user's, whose dock is not shown yet.
    pub fn add_page(&mut self, name: &str, sealed: String) {
        let id = self.pages.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        self.pages.push(Web { id, name: if name.is_empty() { "Browser".into() } else { name.into() }, sealed });
        self.places.push(Place { shown: false, ..Dock::Page(id).usual() });
    }

    /// Every dock there is, shown or not.
    pub fn all(&self) -> Vec<Dock> {
        Dock::ALL.into_iter().chain(self.pages.iter().map(|p| Dock::Page(p.id))).collect()
    }

    pub fn name(&self, dock: Dock) -> String {
        let page = self.pages.iter().find(|p| dock == Dock::Page(p.id));
        page.map_or(dock.name(), |p| &p.name).to_owned()
    }

    /// All where they were at first. The user's own pages stay.
    pub fn reset(&mut self) {
        *self = Self { pages: std::mem::take(&mut self.pages), ..Self::default() }.mended();
    }

    pub fn place_mut(&mut self, dock: Dock) -> Option<&mut Place> {
        self.places.iter_mut().find(|p| p.dock == dock)
    }

    fn size_mut(&mut self, area: Area) -> &mut f32 {
        match area {
            Area::Left => &mut self.left,
            Area::Right => &mut self.right,
            Area::Bottom => &mut self.bottom,
        }
    }

    fn within(&self, area: Area) -> impl Iterator<Item = &Place> {
        self.places.iter().filter(move |p| p.shown && p.area == area)
    }

    fn split(&self, whole: Rect) -> Split {
        let mut out = Split { middle: whole, docks: Vec::new(), edges: Vec::new() };
        let order = if self.tall { [Area::Left, Area::Right, Area::Bottom] } else { [Area::Bottom, Area::Left, Area::Right] };
        for area in order {
            let docks: Vec<&Place> = self.within(area).collect();
            if docks.is_empty() {
                continue;
            }
            let rest = out.middle;
            let room = if area == Area::Bottom { rest.height() } else { rest.width() };
            let size = |wanted: f32| wanted.min(room - PREVIEW - GAP).max(LEAST.min(room / 2.0));
            let (mine, edge) = match area {
                Area::Left => {
                    let x = rest.left() + size(self.left);
                    out.middle.min.x = x + GAP;
                    (rest.with_max_x(x), rest.with_min_x(x).with_max_x(x + GAP))
                }
                Area::Right => {
                    let x = rest.right() - size(self.right);
                    out.middle.max.x = x - GAP;
                    (rest.with_min_x(x), rest.with_min_x(x - GAP).with_max_x(x))
                }
                Area::Bottom => {
                    let y = rest.bottom() - size(self.bottom);
                    out.middle.max.y = y - GAP;
                    (rest.with_min_y(y), rest.with_min_y(y - GAP).with_max_y(y))
                }
            };
            out.edges.push((Edge::Side, area, edge));
            let across = area == Area::Bottom;
            let (from, long) = if across { (mine.left(), mine.width()) } else { (mine.top(), mine.height()) };
            let free = long - GAP * (docks.len() - 1) as f32;
            let total: f32 = docks.iter().map(|p| p.share).sum();
            let part = |from: f32, to: f32| if across { mine.with_min_x(from).with_max_x(to) } else { mine.with_min_y(from).with_max_y(to) };
            let mut at = from;
            for (n, place) in docks.iter().enumerate() {
                let end = at + free * place.share / total;
                out.docks.push((place.dock, area, part(at, end)));
                if let Some(next) = docks.get(n + 1) {
                    out.edges.push((Edge::Between(place.dock, next.dock), area, part(end, end + GAP)));
                }
                at = end + GAP;
            }
        }
        out
    }

    /// Moves an edge to where the mouse is.
    fn pull(&mut self, edge: Edge, area: Area, whole: Rect, to: Pos2) {
        let split = self.split(whole);
        match edge {
            Edge::Side => {
                *self.size_mut(area) = match area {
                    Area::Left => to.x - whole.left(),
                    Area::Right => whole.right() - to.x,
                    Area::Bottom => whole.bottom() - to.y,
                }
                .max(LEAST);
            }
            Edge::Between(one, two) => {
                let rect = |dock: Dock| split.docks.iter().find(|(d, ..)| *d == dock).map(|(.., r)| *r);
                let (Some(first), Some(second)) = (rect(one), rect(two)) else { return };
                let (from, end, at) = if area == Area::Bottom { (first.left(), second.right(), to.x) } else { (first.top(), second.bottom(), to.y) };
                let long = end - from - GAP;
                let along = ((at - from) / long).clamp((LEAST / long).min(0.5), 1.0 - (LEAST / long).min(0.5));
                let share = |layout: &Self, dock: Dock| layout.places.iter().find(|p| p.dock == dock).map_or(1.0, |p| p.share);
                let both = share(self, one) + share(self, two);
                for (dock, share) in [(one, both * along), (two, both * (1.0 - along))] {
                    self.place_mut(dock).into_iter().for_each(|p| p.share = share);
                }
            }
        }
    }

    /// Puts a dock before the one that is the `at`th of `area`, counted without itself.
    fn put(&mut self, dock: Dock, area: Area, at: usize) {
        let Some(from) = self.places.iter().position(|p| p.dock == dock) else { return };
        let mut place = self.places.remove(from);
        let there: Vec<Dock> = self.within(area).map(|p| p.dock).collect();
        let shares: f32 = self.within(area).map(|p| p.share).sum();
        place.share = if place.area == area { place.share } else if there.is_empty() { 1.0 } else { shares / there.len() as f32 };
        (place.area, place.shown) = (area, true);
        let to = there.get(at).and_then(|next| self.places.iter().position(|p| p.dock == *next)).unwrap_or(self.places.len());
        self.places.insert(to, place);
    }
}

impl Split {
    /// Where `dock` would go if it was let go at `at`, and what to show for it.
    fn drop_at(&self, dock: Dock, at: Pos2) -> Option<(Area, usize, Rect)> {
        for area in [Area::Left, Area::Right, Area::Bottom] {
            let others = self.docks.iter().filter(|(_, a, _)| *a == area);
            let mut before = 0;
            for (one, _, rect) in others {
                if *one == dock {
                    if rect.contains(at) {
                        return None;
                    }
                    continue;
                }
                if rect.contains(at) {
                    let (first, second) = if area == Area::Bottom { rect.split_left_right_at_fraction(0.5) } else { rect.split_top_bottom_at_fraction(0.5) };
                    return Some(if first.contains(at) { (area, before, first) } else { (area, before + 1, second) });
                }
                before += 1;
            }
        }
        let m = self.middle;
        let quarter = vec2(m.width() / 4.0, m.height() / 4.0);
        let sides = [(Area::Left, m.with_max_x(m.left() + quarter.x)), (Area::Right, m.with_min_x(m.right() - quarter.x)), (Area::Bottom, m.with_min_y(m.bottom() - quarter.y))];
        sides.into_iter().find(|(_, r)| r.contains(at)).map(|(area, r)| (area, usize::MAX, r))
    }
}

impl Desk {
    /// The preview and everything around it.
    pub(super) fn docks(&mut self, ui: &mut Ui) {
        let whole = ui.available_rect_before_wrap();
        let split = self.prefs.layout.split(whole);
        self.page_rooms.clear();
        ui.scope_builder(egui::UiBuilder::new().id_salt("preview").max_rect(split.middle), |ui| self.preview(ui));
        let mut moving = None;
        for (dock, _, rect) in &split.docks {
            if self.dock(ui, *dock, *rect) {
                moving = Some(*dock);
            }
        }
        if !self.prefs.layout.locked {
            for (edge, area, rect) in &split.edges {
                let across = (*area == Area::Bottom) == matches!(edge, Edge::Between(..));
                let response = ui.interact(rect.expand(1.0), Id::unique(("edge", area, edge)), Sense::drag());
                let response = response.on_hover_and_drag_cursor(if across { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
                if response.hovered() || response.dragged() {
                    ui.painter().rect_filled(rect.shrink(1.0), 1, tone().line);
                }
                if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                    self.prefs.layout.pull(*edge, *area, whole, at);
                }
            }
        }
        if moving.is_some() {
            // They would be over what shows where it goes.
            self.page_rooms.clear();
        }
        if let (Some(dock), Some(at)) = (moving, ui.input(|i| i.pointer.latest_pos())) {
            let to = split.drop_at(dock, at);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("moving")));
            if let Some((_, _, rect)) = to {
                painter.rect(rect, CornerRadius::same(4), tone().select.gamma_multiply(0.35), Stroke::new(2.0, tone().line), StrokeKind::Inside);
            }
            let words = painter.layout_no_wrap(self.prefs.layout.name(dock), look::strong(13.0), tone().text);
            let label = Rect::from_min_size(at + vec2(12.0, 12.0), words.size() + vec2(16.0, 8.0));
            painter.rect_filled(label, CornerRadius::same(4), tone().raised);
            painter.galley(label.min + vec2(8.0, 4.0), words, tone().text);
            if ui.input(|i| i.pointer.any_released())
                && let Some((area, before, _)) = to
            {
                self.prefs.layout.put(dock, area, before);
            }
        }
    }

    /// Draws one, and says whether it is being moved.
    fn dock(&mut self, ui: &mut Ui, dock: Dock, rect: Rect) -> bool {
        let (locked, name) = (self.prefs.layout.locked, self.prefs.layout.name(dock));
        ui.painter().rect_filled(rect, CornerRadius::same(4), tone().panel);
        let bar = rect.with_max_y(rect.top() + TITLE);
        let title = ui.interact(bar, Id::unique(("dock", dock)), if locked { Sense::hover() } else { Sense::drag() });
        look::short_text(ui.painter(), pos2(bar.left() + 8.0, bar.center().y), bar.width() - 32.0, &name, look::strong(13.0), tone().text);
        if !locked && title.contains_pointer() | ui.rect_contains_pointer(bar) {
            let close = Rect::from_center_size(pos2(bar.right() - 13.0, bar.center().y), vec2(18.0, 18.0));
            let hide = ui.interact(close, Id::unique(("hide", dock)), Sense::click());
            hide.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Hide {name}")));
            look::icon(ui.painter(), close, Icon::Close, if hide.hovered() { tone().text } else { tone().dim });
            if hide.on_hover_text("Hide. It comes back with the menu Docks.").clicked() {
                self.prefs.layout.place_mut(dock).into_iter().for_each(|p| p.shown = false);
            }
        }
        let body = Rect::from_min_max(pos2(rect.left() + 5.0, bar.bottom()), rect.max - vec2(5.0, 5.0));
        ui.scope_builder(egui::UiBuilder::new().id_salt(dock).max_rect(body), |ui| {
            ui.set_clip_rect(body.expand(3.0).intersect(ui.clip_rect()));
            match dock {
                Dock::Scenes => self.scenes(ui),
                Dock::Sources => self.sources(ui),
                Dock::Mixer => self.mixer(ui),
                Dock::Platforms => self.platforms(ui),
                Dock::Transitions => self.transitions(ui),
                Dock::Controls => self.controls(ui),
                Dock::Chat => self.chat_dock(ui),
                Dock::Activity => self.activity_dock(ui),
                Dock::Stats => self.stats(ui),
                Dock::Page(id) => self.page_dock(ui, id),
            }
        });
        title.dragged() || title.drag_stopped()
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
    let mut job = egui::text::LayoutJob::simple(text.into(), egui::FontId::proportional(12.0), tone().dim, rect.width() - 16.0);
    job.halign = egui::Align::Center;
    let galley = ui.painter().layout_job(job);
    let at = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).center_top();
    ui.painter().with_clip_rect(rect).galley(at, galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect { min: Pos2::ZERO, max: Pos2 { x: 1280.0, y: 760.0 } };

    #[test]
    fn nothing_overlaps_and_all_is_used() {
        for tall in [false, true] {
            let mut layout = Layout { tall, ..Layout::default() };
            layout.put(Dock::Scenes, Area::Left, 0);
            layout.put(Dock::Stats, Area::Right, 0);
            layout.put(Dock::Sources, Area::Left, usize::MAX);
            let split = layout.split(WINDOW);
            let mut all: Vec<Rect> = split.docks.iter().map(|d| d.2).chain(split.edges.iter().map(|e| e.2)).collect();
            all.push(split.middle);
            let area: f32 = all.iter().map(|r| r.area()).sum();
            assert!((area - WINDOW.area()).abs() < 10.0, "{area}");
            for (n, one) in all.iter().enumerate() {
                assert!(one.is_positive() && all[n + 1..].iter().all(|two| one.intersect(*two).area() < 1.0 || !one.intersect(*two).is_positive()));
            }
            let left: Vec<Dock> = split.docks.iter().filter(|d| d.1 == Area::Left).map(|d| d.0).collect();
            assert_eq!(left, [Dock::Scenes, Dock::Sources]);
        }
    }

    #[test]
    fn an_edge_follows_the_mouse_and_leaves_room() {
        let mut layout = Layout::default();
        layout.pull(Edge::Side, Area::Bottom, WINDOW, pos2(300.0, 460.0));
        assert!((layout.split(WINDOW).middle.bottom() - (460.0 - GAP)).abs() < 1.0);
        layout.pull(Edge::Side, Area::Bottom, WINDOW, pos2(300.0, -500.0));
        assert!(layout.split(WINDOW).middle.height() >= PREVIEW - 1.0);
        layout.pull(Edge::Between(Dock::Scenes, Dock::Sources), Area::Bottom, WINDOW, pos2(200.0, 700.0));
        let split = layout.split(WINDOW);
        assert!((split.docks[0].2.right() - 200.0).abs() < 5.0, "{:?}", split.docks[0]);
        layout.pull(Edge::Between(Dock::Scenes, Dock::Sources), Area::Bottom, WINDOW, pos2(-200.0, 700.0));
        assert!(layout.split(WINDOW).docks[0].2.width() >= LEAST - 1.0);
    }

    #[test]
    fn a_dock_is_dropped_beside_another_or_at_an_empty_side() {
        let mut layout = Layout::default();
        let split = layout.split(WINDOW);
        let sources = split.docks[1].2;
        assert_eq!(split.drop_at(Dock::Controls, sources.left_center() + vec2(5.0, 0.0)).map(|d| (d.0, d.1)), Some((Area::Bottom, 1)));
        assert!(split.drop_at(Dock::Sources, sources.center()).is_none() && split.drop_at(Dock::Sources, split.middle.center()).is_none());
        let (area, at, _) = split.drop_at(Dock::Controls, split.middle.left_center() + vec2(9.0, 0.0)).unwrap();
        layout.put(Dock::Controls, area, at);
        assert_eq!(layout.within(Area::Left).map(|p| p.dock).collect::<Vec<_>>(), [Dock::Controls]);
        layout.put(Dock::Controls, Area::Bottom, 1);
        assert_eq!(layout.within(Area::Bottom).map(|p| p.dock).collect::<Vec<_>>(), [Dock::Scenes, Dock::Controls, Dock::Sources, Dock::Mixer, Dock::Platforms, Dock::Transitions]);
    }

    #[test]
    fn a_file_of_another_version_is_made_right() {
        let json = r#"{"places": [{"dock": "hologram", "area": "left", "share": 1, "shown": true}, {"dock": "mixer", "area": "left", "share": -3, "shown": true}, {"dock": "mixer", "area": "right", "share": 1, "shown": true}], "left": 1}"#;
        let layout = serde_json::from_str::<Layout>(json).unwrap().mended();
        assert_eq!((layout.places.len(), layout.places[0].dock, layout.places[0].area, layout.left), (Dock::ALL.len(), Dock::Mixer, Area::Left, LEAST));
        assert!(layout.places[0].share > 0.0);
    }

    #[test]
    fn a_page_has_a_dock_for_as_long_as_there_is_one() {
        let json = r#"{"places": [{"dock": {"page": 7}, "area": "left", "share": 1, "shown": true}, {"dock": {"page": 3}, "area": "left", "share": 2, "shown": false}], "pages": [{"id": 3, "name": "Chat", "sealed": ""}, {"id": 3, "name": "Twice", "sealed": ""}, {"id": 4, "name": "New", "sealed": ""}]}"#;
        let mut layout = serde_json::from_str::<Layout>(json).unwrap().mended();
        assert_eq!((layout.places.len(), layout.pages.len(), layout.places[0].dock, layout.places[0].area), (Dock::ALL.len() + 2, 2, Dock::Page(3), Area::Left));
        assert_eq!((layout.name(Dock::Page(3)), layout.name(Dock::Mixer)), ("Chat".into(), "Audio Mixer".into()));
        layout.reset();
        let place = layout.places.iter().find(|p| p.dock == Dock::Page(3)).unwrap();
        assert_eq!((layout.pages.len(), place.area, place.shown), (2, Area::Right, true));
        assert_eq!(serde_json::from_str::<Layout>(&serde_json::to_string(&layout).unwrap()).unwrap(), layout);
    }
}
