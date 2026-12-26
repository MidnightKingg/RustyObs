//! The preview: what is recorded and streamed, and on it the layers to move, size, turn and crop.

use egui::{Color32, CursorIcon, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, vec2};
use umbercast_core::geometry::{Handle, Point, Rect as Room, Turned, guides, snap};
use umbercast_core::group::Lens;
use umbercast_core::project::{Crop, Id, Layer, Project, Size};

use super::{Desk, PREVIEW, PROGRAM, context_menu, show_picture};
use crate::look::tone;
use crate::settings::Snap;
use crate::stage::Shows;

/// Lines that something snapped to.
const SNAPPED: Color32 = Color32::from_rgb(0x46, 0xD1, 0x7B);
/// How high the strip below the preview is.
const BAR: f32 = 30.0;
/// How far from the box its handle for turning is.
const STEM: f32 = 24.0;

/// How the preview is looked at.
#[derive(Default)]
pub(super) struct Look {
    /// Pixels of the window for one of the canvas; none to fit it in.
    pub zoom: Option<f32>,
    /// How far its middle is from that of the preview.
    pub pan: Vec2,
    /// Nothing can be moved with the mouse.
    pub locked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Grip {
    Body,
    Side(Handle),
    Turn,
}

/// What is being done to a layer.
pub(super) struct Drag {
    layer: Id,
    grip: Grip,
    /// How it was, and where the mouse was then.
    start: Layer,
    from: Point,
    /// Others that are moved along.
    others: Vec<Layer>,
}

/// What is held down meanwhile.
#[derive(Clone, Copy, Default)]
pub(super) struct Held {
    /// Shift: any shape.
    free: bool,
    /// Alt: cuts instead of sizing.
    cut: bool,
    /// Ctrl: does not snap.
    loose: bool,
}

/// The guides that something lies on, across and down.
type Hits = (Option<f32>, Option<f32>);

/// The layer as it is with the mouse at `to`. `picture` is how large its picture is.
fn dragged(drag: &Drag, to: Point, picture: Option<Size>, lines: (&[f32], &[f32]), reach: f32, held: Held) -> (Layer, Hits) {
    let mut layer = drag.start.clone();
    let was = layer.drawn(picture);
    let mut hits = (None, None);
    let near = |edges: &[f32], lines: &[f32]| if held.loose { None } else { snap(edges, lines, reach) };
    match drag.grip {
        Grip::Body => {
            let (dx, dy) = (to.0 - drag.from.0, to.1 - drag.from.1);
            let b = was.bounds();
            let (x, y) = (b.x + dx, b.y + dy);
            let across = near(&[x, x + b.w / 2.0, x + b.w], lines.0);
            let down = near(&[y, y + b.h / 2.0, y + b.h], lines.1);
            layer.place.x += dx + across.map_or(0.0, |(by, _)| by);
            layer.place.y += dy + down.map_or(0.0, |(by, _)| by);
            hits = (across.map(|h| h.1), down.map(|h| h.1));
        }
        Grip::Turn => {
            let (cx, cy) = was.rect.centre();
            let degrees = (to.0 - cx).atan2(cy - to.1).to_degrees().rem_euclid(360.0);
            let even = (degrees / 45.0).round() * 45.0;
            layer.degrees = if !held.loose && (degrees - even).abs() < 4.0 { even % 360.0 } else { degrees.round() % 360.0 };
        }
        Grip::Side(handle) if held.cut && picture.is_some() => {
            let size = picture.unwrap_or((1, 1));
            layer.crop = cropped(&layer.crop, size, &was, handle, to);
            // What is left stays where it is, as large as it is.
            let (old, new) = (drag.start.crop.window(size), layer.crop.window(size));
            let (across, down) = (new.w / old.w, new.h / old.h);
            layer.place = was.pulled(handle, part(&was, handle, across, down), false);
        }
        Grip::Side(handle) => {
            // Where the handle would be: the mouse may have taken it a little beside its middle.
            let on = handle.on(&was);
            let mut to = (on.0 + to.0 - drag.from.0, on.1 + to.1 - drag.from.1);
            let upright = was.degrees % 90.0 == 0.0;
            let (across, down) = (near(&[to.0], lines.0).filter(|_| upright), near(&[to.1], lines.1).filter(|_| upright));
            to = (to.0 + across.map_or(0.0, |h| h.0), to.1 + down.map_or(0.0, |h| h.0));
            let free = held.free || picture.is_none();
            layer.place = was.pulled(handle, to, !free);
            layer.stretch = layer.stretch || free && picture.is_some();
            // A line is only shown if an edge is on it: a kept shape can miss one of two.
            let b = Turned { rect: layer.place, degrees: was.degrees }.bounds();
            let on = |hit: Option<(f32, f32)>, from: f32, long: f32| hit.map(|h| h.1).filter(|line| (line - from).abs() < 0.5 || (line - from - long).abs() < 0.5);
            hits = (on(across, b.x, b.w), on(down, b.y, b.h));
        }
    }
    (layer, hits)
}

/// Where `handle` is once the box is `across` and `down` times as large, and the other side has stayed.
fn part(was: &Turned, handle: Handle, across: f32, down: f32) -> Point {
    let along = |side: i8, times: f32| match side {
        1 => times,
        -1 => 1.0 - times,
        _ => 0.5,
    };
    was.at(along(handle.0, across), along(handle.1, down))
}

/// The crop with the side at `handle` moved to `to`.
fn cropped(old: &Crop, size: Size, was: &Turned, handle: Handle, to: Point) -> Crop {
    let window = old.window(size);
    let to = was.pulled(handle, to, false);
    // How many pixels of the picture are cut off, or come back.
    let cut = |of: u32, share: f32, now: f32, before: f32| ((1.0 - now / before) * share * of as f32).round() as i64;
    let (across, down) = (cut(size.0, window.w, to.w, was.rect.w), cut(size.1, window.h, to.h, was.rect.h));
    // One pixel is left at least.
    let side = |value: u32, by: i64, other: u32, of: u32| (i64::from(value) + by).clamp(0, i64::from(of.saturating_sub(other + 1))) as u32;
    let mut new = *old;
    match handle.0 {
        -1 => new.left = side(old.left, across, old.right, size.0),
        1 => new.right = side(old.right, across, old.left, size.0),
        _ => {}
    }
    match handle.1 {
        -1 => new.top = side(old.top, down, old.bottom, size.1),
        1 => new.bottom = side(old.bottom, down, old.top, size.1),
        _ => {}
    }
    new
}

/// The arrow for pulling at `handle` of a box that is turned.
fn cursor(handle: Handle, degrees: f32) -> CursorIcon {
    let angle = f32::from(handle.1).atan2(f32::from(handle.0)).to_degrees() + degrees;
    match (angle / 45.0).round() as i32 & 3 {
        0 => CursorIcon::ResizeHorizontal,
        1 => CursorIcon::ResizeNwSe,
        2 => CursorIcon::ResizeVertical,
        _ => CursorIcon::ResizeNeSw,
    }
}

/// Where the canvas is in the window, or what is in a group on it.
#[derive(Clone, Copy)]
struct Sight {
    rect: Rect,
    scale: f32,
    lens: Option<Lens>,
}

impl Sight {
    fn to(self, at: Point) -> Pos2 {
        let (x, y) = self.lens.map_or(at, |lens| lens.out(at));
        self.rect.min + vec2(x, y) * self.scale
    }

    fn from(self, at: Pos2) -> Point {
        let v = (at - self.rect.min) / self.scale;
        self.lens.map_or((v.x, v.y), |lens| lens.back((v.x, v.y)))
    }

    /// How many pixels of the window one of the layer's is.
    fn grain(self) -> f32 {
        let (across, down) = self.lens.map_or((1.0, 1.0), |lens| lens.scale());
        self.scale * (across * down).abs().sqrt()
    }

    fn degrees(self) -> f32 {
        self.lens.map_or(0.0, |lens| lens.degrees())
    }

    fn stem(self, of: &Turned) -> (Pos2, Pos2) {
        let (foot, middle) = (self.to(of.at(0.5, 0.0)), self.to(of.rect.centre()));
        let away = (foot - middle).normalized();
        (foot, foot + if away.is_finite() { away * STEM } else { vec2(0.0, -STEM) })
    }
}

impl Desk {
    pub(super) fn preview(&mut self, ui: &mut Ui) {
        let mut room = ui.available_rect_before_wrap();
        if self.prefs.toolbar {
            let bar = room.with_min_y(room.bottom() - BAR);
            room.max.y = bar.top() - 4.0;
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| self.toolbar(ui));
        }
        if self.prefs.studio.on {
            return self.both(ui, room);
        }
        ui.scope_builder(egui::UiBuilder::new().id_salt("canvas").max_rect(room), |ui| self.canvas(ui, room));
    }

    /// Where the canvas is, after the wheel and the middle button have had their way.
    fn sight(&mut self, ui: &Ui, room: Rect, response: &egui::Response) -> Sight {
        let size = vec2(self.project.canvas.0 as f32, self.project.canvas.1 as f32);
        let inner = room.shrink(4.0);
        let fits = (inner.width() / size.x).min(inner.height() / size.y).max(0.01);
        let pixel = ui.ctx().pixels_per_point();
        let mut scale = self.sight.zoom.map_or(fits, |z| z / pixel);
        let wheel = ui.input(|i| i.smooth_scroll_delta().y + i.zoom_delta().ln() * 400.0);
        if wheel != 0.0 && response.contains_pointer() && (self.sight.zoom.is_some() || ui.input(|i| i.modifiers.command)) {
            let new = (scale * (wheel / 400.0).exp()).clamp(fits.min(0.05), 16.0);
            // What is under the mouse stays there.
            let at = response.hover_pos().unwrap_or(inner.center()) - inner.center();
            self.sight.pan = at - (at - self.sight.pan) * (new / scale);
            (scale, self.sight.zoom) = (new, Some(new * pixel));
        }
        if self.sight.zoom.is_none() {
            self.sight.pan = Vec2::ZERO;
        } else if response.dragged_by(egui::PointerButton::Middle) {
            self.sight.pan += response.drag_delta();
        }
        let most = ((size * scale + inner.size()) / 2.0 - vec2(40.0, 40.0)).max(Vec2::ZERO);
        self.sight.pan = self.sight.pan.clamp(-most, most);
        Sight { rect: Rect::from_center_size(inner.center() + self.sight.pan, size * scale), scale, lens: None }
    }

    pub(super) fn canvas(&mut self, ui: &mut Ui, room: Rect) {
        let response = ui.allocate_rect(room, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Preview"));
        let sight = self.sight(ui, room, &response);
        ui.set_clip_rect(room);
        let (id, there) = if self.prefs.studio.on { (PREVIEW, self.view.preview.is_some()) } else { (PROGRAM, self.view.program.is_some()) };
        show_picture(ui, sight.rect, id, there);
        if self.sight.locked {
            self.drag = None;
        } else {
            self.handle(ui, sight, &response);
        }
        if response.has_focus() {
            self.focused = true;
            let arrows = egui::EventFilter { horizontal_arrows: self.chosen.is_some(), vertical_arrows: self.chosen.is_some(), ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
        }
        let mouse = response.hover_pos().or(response.interact_pointer_pos());
        context_menu(ui, &response).show(|ui| match self.chosen {
            Some(id) => self.source_menu(ui, id),
            None => {
                if ui.button("Add Source").clicked() {
                    self.add_source();
                }
                if ui.button("Screenshot (Preview)").clicked() {
                    let view = self.studio.view();
                    self.shoot(view.preview.or(view.program));
                }
                ui.checkbox(&mut self.sight.locked, "Lock Preview");
                ui.separator();
                self.projector_menu(ui, "Preview", Shows::Preview);
            }
        });
        if self.sight.locked {
            return;
        }
        let painter = ui.painter_at(room);
        let line = |layer: &Layer| Stroke::new(1.5, if layer.locked { tone().warn } else { ink(self.prefs.colors.chosen) });
        for layer in self.also.iter().filter_map(|id| self.project.layer(*id)).filter(|l| l.visible && self.has_picture(l)) {
            outline(&painter, self.on(sight, layer.id), &layer.drawn(self.size_of(layer)), line(layer));
        }
        let Some(id) = self.chosen else { return };
        let Some(layer) = self.project.layer(id).filter(|l| l.visible && self.has_picture(l)) else { return };
        let (drawn, sight, color) = (layer.drawn(self.size_of(layer)), self.on(sight, id), line(layer).color);
        outline(&painter, sight, &drawn, line(layer));
        let corners = drawn.corners().map(|p| sight.to(p));
        for (side, cut) in [layer.crop.top, layer.crop.right, layer.crop.bottom, layer.crop.left].into_iter().enumerate() {
            if cut > 0 {
                painter.line_segment([corners[side], corners[(side + 1) % 4]], Stroke::new(2.0, ink(self.prefs.colors.cropped)));
            }
        }
        if layer.locked {
            return;
        }
        let (foot, knob) = sight.stem(&drawn);
        painter.line_segment([foot, knob], Stroke::new(1.5, color));
        painter.circle_filled(knob, 5.0, color);
        for handle in Handle::ALL {
            let hot = self.drag.as_ref().map_or_else(|| mouse.is_some_and(|m| m.distance(sight.to(handle.on(&drawn))) < 9.0), |d| d.grip == Grip::Side(handle));
            painter.rect_filled(Rect::from_center_size(sight.to(handle.on(&drawn)), Vec2::splat(if hot { 11.0 } else { 8.0 })), 0, color);
        }
    }

    /// How large the picture of a layer is.
    pub(super) fn size_of(&self, layer: &Layer) -> Option<Size> {
        super::picture_size(self.project.input(layer.input)?, self.project.canvas, &self.view.sizes)
    }

    /// How the canvas is seen by a layer: in a group, by its own measure.
    fn on(&self, sight: Sight, layer: Id) -> Sight {
        Sight { lens: self.project.lens(layer), ..sight }
    }

    /// The topmost of these layers that can be taken at a point.
    fn topmost(&self, layers: &[Layer], at: Point) -> Option<Id> {
        layers.iter().rev().filter(|l| l.visible && !l.locked && self.has_picture(l)).find(|l| l.drawn(self.size_of(l)).contains(at)).map(|l| l.id)
    }

    /// The topmost layer at a place that can be taken: a group is one, unless something in it is chosen, or
    /// `inside` is asked for.
    fn under(&self, sight: Sight, at: Pos2, inside: bool) -> Option<Id> {
        let top = self.topmost(&self.project.scene().layers, sight.from(at))?;
        let open = inside || self.chosen.and_then(|id| self.project.holder(id)).is_some_and(|h| h.id == top);
        let group = self.project.layer(top).and_then(|l| self.project.group(l.input)).filter(|_| open);
        let member = group.and_then(|g| self.topmost(&g.layers, self.on(sight, g.layers.first()?.id).from(at)));
        member.or(Some(top))
    }

    fn grip(&self, sight: Sight, at: Pos2) -> Option<Grip> {
        let sight = self.on(sight, self.chosen?);
        let layer = self.project.layer(self.chosen?).filter(|l| l.visible && !l.locked && self.has_picture(l))?;
        let drawn = layer.drawn(self.size_of(layer));
        if at.distance(sight.stem(&drawn).1) < 10.0 {
            return Some(Grip::Turn);
        }
        let near = |h: &Handle| at.distance(sight.to(h.on(&drawn)));
        let nearest = Handle::ALL.into_iter().min_by(|a, b| near(a).total_cmp(&near(b)))?;
        if near(&nearest) < 9.0 {
            return Some(Grip::Side(nearest));
        }
        drawn.contains(sight.from(at)).then_some(Grip::Body)
    }

    fn handle(&mut self, ui: &mut Ui, sight: Sight, response: &egui::Response) {
        // Where the button went down, not where the mouse was when it became a drag.
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            let mut grip = self.grip(sight, at);
            if grip.is_none() {
                let under = self.under(sight, at, false);
                match under.filter(|id| self.also.contains(id)) {
                    // One of those that are chosen already: all go along.
                    Some(id) => {
                        self.also.retain(|other| *other != id);
                        self.also.extend(self.chosen.replace(id));
                    }
                    None => self.choose(under),
                }
                grip = self.chosen.map(|_| Grip::Body);
            }
            let layer = self.chosen.and_then(|id| self.project.layer(id)).cloned();
            let beside = |l: &&Layer| !l.locked && self.also.contains(&l.id);
            let others = layer.iter().flat_map(|l| self.project.beside(l.id).iter().filter(beside)).cloned().collect();
            self.drag = grip.zip(layer).map(|(grip, start)| Drag { layer: start.id, grip, from: self.on(sight, start.id).from(at), start, others });
        }
        let mouse = response.interact_pointer_pos().or(response.hover_pos());
        if response.clicked() || response.secondary_clicked() {
            let grip = mouse.and_then(|at| self.grip(sight, at));
            let under = mouse.and_then(|at| self.under(sight, at, false));
            if response.clicked() && ui.input(|i| i.modifiers.command) {
                under.into_iter().for_each(|id| self.also_choose(id));
            } else if !matches!(grip, Some(Grip::Side(_) | Grip::Turn)) && !(response.secondary_clicked() && under.is_some_and(|id| self.is_chosen(id))) {
                self.choose(under);
            }
        }
        if response.double_clicked() {
            let inside = mouse.and_then(|at| self.under(sight, at, true));
            self.choose(inside);
        }
        if !response.dragged() {
            self.drag = None;
            let Some(at) = response.hover_pos() else { return };
            let degrees = self.chosen.and_then(|id| self.project.layer(id)).map_or(0.0, |l| l.degrees);
            match self.grip(sight, at) {
                Some(Grip::Side(handle)) => ui.set_cursor_icon(cursor(handle, degrees + self.on(sight, self.chosen.unwrap_or(0)).degrees())),
                Some(Grip::Turn) => ui.set_cursor_icon(CursorIcon::Grab),
                Some(Grip::Body) => ui.set_cursor_icon(CursorIcon::Move),
                None => {
                    if let Some(layer) = self.under(sight, at, false).and_then(|id| self.project.layer(id)) {
                        outline(&ui.painter_at(response.rect), self.on(sight, layer.id), &layer.drawn(self.size_of(layer)), Stroke::new(1.0, ink(self.prefs.colors.over)));
                    }
                }
            }
            return;
        }
        let (Some(drag), Some(at)) = (&self.drag, mouse) else { return };
        let sight = self.on(sight, drag.layer);
        let held = ui.input(|i| Held { free: i.modifiers.shift, cut: i.modifiers.alt, loose: i.modifiers.command || !self.prefs.snap.on });
        let (across, down) = lines(&self.project, &self.all_chosen(), self.prefs.snap, |l| self.size_of(l));
        let (new, hits) = dragged(drag, sight.from(at), self.size_of(&drag.start), (&across, &down), self.prefs.snap.reach / sight.grain(), held);
        ui.set_cursor_icon(match drag.grip {
            Grip::Side(handle) => cursor(handle, new.degrees + sight.degrees()),
            Grip::Turn => CursorIcon::Grabbing,
            Grip::Body => CursorIcon::Move,
        });
        // Far enough to reach over all of the canvas, also in a group.
        const FAR: f32 = 50_000.0;
        let ends = [hits.0.map(|x| [(x, -FAR), (x, FAR)]), hits.1.map(|y| [(-FAR, y), (FAR, y)])];
        for ends in ends.into_iter().flatten() {
            ui.painter_at(sight.rect.intersect(ui.clip_rect())).line_segment(ends.map(|p| sight.to(p)), Stroke::new(1.0, SNAPPED));
        }
        let (dx, dy) = (new.place.x - drag.start.place.x, new.place.y - drag.start.place.y);
        for other in drag.others.iter().filter(|_| drag.grip == Grip::Body) {
            if let Some(layer) = self.project.layer_mut(other.id) {
                (layer.place.x, layer.place.y) = (other.place.x + dx, other.place.y + dy);
            }
        }
        if let Some(layer) = self.project.layer_mut(new.id) {
            *layer = new;
        }
    }
}

/// The edges that the layers beside those that are moved have, and the canvas. A group has no edges for what
/// is in it: it goes along with that.
fn lines(project: &Project, moved: &[Id], to: Snap, size_of: impl Fn(&Layer) -> Option<Size>) -> (Vec<f32>, Vec<f32>) {
    let first = moved.first().copied().unwrap_or(0);
    let to = Snap { edges: to.edges && project.holder(first).is_none(), centre: to.centre && project.holder(first).is_none(), ..to };
    let others: Vec<Room> = project.beside(first).iter().filter(|l| to.sources && !moved.contains(&l.id) && l.visible && project.input(l.input).is_some_and(|i| !i.source.is_sound())).map(|l| l.drawn(size_of(l)).bounds()).collect();
    let (w, h) = (project.canvas.0 as f32, project.canvas.1 as f32);
    (guides(w, to.edges, to.centre, others.iter().map(|b| (b.x, b.w))), guides(h, to.edges, to.centre, others.iter().map(|b| (b.y, b.h))))
}

pub(super) fn ink([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn outline(painter: &egui::Painter, sight: Sight, of: &Turned, stroke: Stroke) {
    painter.add(Shape::closed_line(of.corners().map(|p| sight.to(p)).to_vec(), Stroke::new(stroke.width + 1.5, Color32::from_black_alpha(90))));
    painter.add(Shape::closed_line(of.corners().map(|p| sight.to(p)).to_vec(), stroke));
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: Option<Size> = Some((400, 200));

    fn drag(grip: Grip) -> Drag {
        let mut project = Project::new((1920, 1080));
        let id = project.add_input(umbercast_core::project::Source::Color { rgb: [0; 3], seen: 1.0 }, Room::new(100.0, 100.0, 800.0, 400.0));
        let start = project.layer(id).unwrap().clone();
        let from = match grip {
            Grip::Side(handle) => handle.on(&start.drawn(PICTURE)),
            _ => start.place.centre(),
        };
        Drag { layer: id, grip, start, from, others: Vec::new() }
    }

    fn at(drag: &Drag, dx: f32, dy: f32, held: Held) -> (Layer, Hits) {
        let all = [0.0, 960.0, 1920.0];
        dragged(drag, (drag.from.0 + dx, drag.from.1 + dy), PICTURE, (&all, &all), 10.0, held)
    }

    #[test]
    fn moving_snaps_to_the_nearest_line() {
        let drag = drag(Grip::Body);
        let (layer, hits) = at(&drag, -95.0, 40.0, Held::default());
        assert_eq!((layer.place, hits), (Room::new(0.0, 140.0, 800.0, 400.0), (Some(0.0), None)));
        let (layer, hits) = at(&drag, -95.0, 40.0, Held { loose: true, ..Held::default() });
        assert_eq!((layer.place.x, hits), (5.0, (None, None)));
    }

    #[test]
    fn a_picture_keeps_its_shape_unless_shift_is_held() {
        let drag = drag(Grip::Side(Handle(1, 1)));
        let (layer, _) = at(&drag, 400.0, 0.0, Held::default());
        assert_eq!((layer.place, layer.stretch), (Room::new(100.0, 100.0, 1200.0, 600.0), false));
        let (layer, _) = at(&drag, 400.0, 0.0, Held { free: true, ..Held::default() });
        assert_eq!((layer.place, layer.stretch), (Room::new(100.0, 100.0, 1200.0, 400.0), true));
    }

    #[test]
    fn a_cut_leaves_the_rest_where_it_was() {
        let cut = Held { cut: true, ..Held::default() };
        let left = drag(Grip::Side(Handle(-1, 0)));
        let (layer, _) = at(&left, 200.0, 0.0, cut);
        assert_eq!((layer.crop, layer.place), (Crop { left: 100, ..Crop::default() }, Room::new(300.0, 100.0, 600.0, 400.0)));
        assert_eq!(layer.drawn(PICTURE).rect, layer.place, "nothing is cut twice");
        // Farther out than the picture is: all of it comes back, and no more.
        let back = Drag { start: layer.clone(), from: Handle(-1, 0).on(&layer.drawn(PICTURE)), ..left };
        let (layer, _) = at(&back, -900.0, 0.0, cut);
        assert_eq!((layer.crop, layer.place), (Crop::default(), Room::new(100.0, 100.0, 800.0, 400.0)));
        let (layer, _) = at(&drag(Grip::Side(Handle(1, 1))), -5000.0, -5000.0, cut);
        assert!(layer.crop.right < 400 && layer.crop.bottom < 200 && layer.place.w > 0.0);
    }

    #[test]
    fn turning_stops_at_even_angles() {
        let drag = drag(Grip::Turn);
        let to = |x: f32, y: f32| dragged(&drag, (drag.from.0 + x, drag.from.1 + y), PICTURE, (&[], &[]), 10.0, Held::default()).0.degrees;
        assert_eq!((to(0.0, -100.0), to(100.0, 3.0), to(-1.0, 100.0), to(-100.0, 0.0), to(20.0, -100.0)), (0.0, 90.0, 180.0, 270.0, 11.0));
    }

    #[test]
    fn the_arrow_turns_with_the_box() {
        assert_eq!(cursor(Handle(1, 0), 0.0), CursorIcon::ResizeHorizontal);
        assert_eq!(cursor(Handle(1, 0), 90.0), CursorIcon::ResizeVertical);
        assert_eq!(cursor(Handle(-1, -1), 0.0), CursorIcon::ResizeNwSe);
        assert_eq!(cursor(Handle(1, -1), 0.0), CursorIcon::ResizeNeSw);
    }
}
