//! The canvas: what is recorded and streamed, and on it the layers to move, size, turn and crop.

use egui::{Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, vec2};
use rusty_core::geometry::{Handle, Point, Rect as Room, Turned, guides, snap};
use rusty_core::project::{Crop, Id, Layer, Project, Size, Source};
use rusty_win::desk;

use super::{Desk, PROGRAM, context_menu, quiet, show_picture};
use crate::look::{self, BONE, GLOW, PATINA, RAISED, RUST};

/// How near an edge comes to a guide, in units of the window, before it jumps there.
const REACH: f32 = 7.0;
/// How far from the box its handle for turning is.
const STEM: f32 = 24.0;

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

/// Where the canvas is in the window.
#[derive(Clone, Copy)]
struct Sight {
    rect: Rect,
    scale: f32,
}

impl Sight {
    fn to(self, (x, y): Point) -> Pos2 {
        self.rect.min + vec2(x, y) * self.scale
    }

    fn from(self, at: Pos2) -> Point {
        let v = (at - self.rect.min) / self.scale;
        (v.x, v.y)
    }

    fn stem(self, of: &Turned) -> (Pos2, Pos2) {
        let (foot, middle) = (self.to(of.at(0.5, 0.0)), self.to(of.rect.centre()));
        let away = (foot - middle).normalized();
        (foot, foot + if away.is_finite() { away * STEM } else { vec2(0.0, -STEM) })
    }
}

impl Desk {
    pub(super) fn canvas(&mut self, ui: &mut Ui) {
        let room = ui.available_rect_before_wrap();
        let (w, h) = (self.project.canvas.0 as f32, self.project.canvas.1 as f32);
        let inner = room.shrink2(vec2(6.0, 6.0));
        let scale = (inner.width() / w).min(inner.height() / h).max(0.01);
        let sight = Sight { rect: Rect::from_center_size(inner.center(), vec2(w, h) * scale), scale };
        let response = ui.allocate_rect(room, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Canvas"));
        show_picture(ui, sight.rect, PROGRAM, self.view.program.is_some());
        // The tally: it is lit while others see or a file gets what is on the canvas.
        let lit = ui.ctx().animate_bool(response.id.with("tally"), self.on_air());
        ui.painter().rect_stroke(sight.rect, CornerRadius::same(2), Stroke::new(3.0, RAISED.lerp_to_gamma(RUST, lit)), StrokeKind::Outside);
        if self.project.scene().layers.is_empty() {
            self.empty(ui, sight.rect);
        }
        self.handle(ui, sight, &response);
        if response.has_focus() {
            self.focused = true;
            let arrows = egui::EventFilter { horizontal_arrows: self.chosen.is_some(), vertical_arrows: self.chosen.is_some(), ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
        }
        let mouse = response.hover_pos().or(response.interact_pointer_pos());
        context_menu(ui, &response).show(|ui| match self.chosen {
            Some(id) => self.layer_menu(ui, id),
            None => {
                ui.label(quiet("Nothing is chosen here."));
            }
        });
        let Some(id) = self.chosen else { return };
        let Some(layer) = self.project.layer(id).filter(|l| l.visible) else { return };
        let drawn = layer.drawn(self.size_of(layer));
        let color = if layer.locked { GLOW } else { PATINA };
        let painter = ui.painter_at(room);
        outline(&painter, sight, &drawn, Stroke::new(1.5, color));
        if layer.locked {
            return;
        }
        let (foot, knob) = sight.stem(&drawn);
        painter.line_segment([foot, knob], Stroke::new(1.5, color));
        painter.circle(knob, 5.0, BONE, Stroke::new(1.5, color));
        for handle in Handle::ALL {
            let hot = self.drag.as_ref().map_or_else(|| mouse.is_some_and(|m| m.distance(sight.to(handle.on(&drawn))) < 9.0), |d| d.grip == Grip::Side(handle));
            // Chamfered, as everything here that can be held.
            let (c, r) = (sight.to(handle.on(&drawn)), if hot { 6.0 } else { 4.5 });
            let k = r * 0.45;
            let corners = [(-r, -k), (-k, -r), (k, -r), (r, -k), (r, k), (k, r), (-k, r), (-r, k)].map(|(x, y)| c + vec2(x, y));
            painter.add(Shape::convex_polygon(corners.to_vec(), BONE, Stroke::new(1.5, color)));
        }
    }

    /// Whether anything is recorded or streamed right now.
    fn on_air(&self) -> bool {
        use crate::reel::Phase;
        let on = |status: &crate::reel::Told| matches!(status.lock().unwrap().phase, Phase::On | Phase::Again);
        self.recording.as_ref().is_some_and(|r| on(&r.status)) || self.broadcast.as_ref().is_some_and(|b| b.channels.iter().any(|c| on(&c.status)))
    }

    fn empty(&mut self, ui: &mut Ui, rect: Rect) {
        let middle = Rect::from_center_size(rect.center(), vec2(rect.width().min(380.0), 90.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(middle), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("This scene is empty").font(look::strong(18.0)));
                ui.label(quiet("Add what it should show with the plus at Sources, or drop a picture here."));
                ui.add_space(4.0);
                if ui.button("Show the main display").clicked()
                    && let Some(display) = desk::displays().into_iter().find(|d| d.primary)
                {
                    self.add(Source::Display { device: display.device, cursor: true }, None);
                }
            });
        });
    }

    /// How large the picture of a layer is, as the stage has it.
    pub(super) fn size_of(&self, layer: &Layer) -> Option<Size> {
        self.view.sizes.get(&layer.input).copied()
    }

    /// The topmost layer at a point that can be taken.
    fn under(&self, at: Point) -> Option<Id> {
        let layers = self.project.scene().layers.iter().rev();
        layers.filter(|l| l.visible && !l.locked).find(|l| l.drawn(self.size_of(l)).contains(at)).map(|l| l.id)
    }

    fn grip(&self, sight: Sight, at: Pos2) -> Option<Grip> {
        let layer = self.project.layer(self.chosen?).filter(|l| l.visible && !l.locked)?;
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
                self.chosen = self.under(sight.from(at));
                grip = self.chosen.map(|_| Grip::Body);
            }
            let layer = self.chosen.and_then(|id| self.project.layer(id)).cloned();
            self.drag = grip.zip(layer).map(|(grip, start)| Drag { layer: start.id, grip, start, from: sight.from(at) });
        }
        let mouse = response.interact_pointer_pos().or(response.hover_pos());
        if response.clicked() || response.secondary_clicked() {
            let grip = mouse.and_then(|at| self.grip(sight, at));
            if !matches!(grip, Some(Grip::Side(_) | Grip::Turn)) {
                self.chosen = mouse.and_then(|at| self.under(sight.from(at)));
            }
        }
        if !response.dragged() {
            self.drag = None;
            let Some(at) = response.hover_pos() else { return };
            let degrees = self.chosen.and_then(|id| self.project.layer(id)).map_or(0.0, |l| l.degrees);
            match self.grip(sight, at) {
                Some(Grip::Side(handle)) => ui.set_cursor_icon(cursor(handle, degrees)),
                Some(Grip::Turn) => ui.set_cursor_icon(CursorIcon::Grab),
                Some(Grip::Body) => ui.set_cursor_icon(CursorIcon::Move),
                None => {
                    if let Some(layer) = self.under(sight.from(at)).and_then(|id| self.project.layer(id)) {
                        outline(&ui.painter_at(response.rect), sight, &layer.drawn(self.size_of(layer)), Stroke::new(1.0, BONE.gamma_multiply(0.7)));
                    }
                }
            }
            return;
        }
        let (Some(drag), Some(at)) = (&self.drag, mouse) else { return };
        let held = ui.input(|i| Held { free: i.modifiers.shift, cut: i.modifiers.alt, loose: i.modifiers.ctrl });
        let (across, down) = lines(&self.project, drag.layer, |l| self.size_of(l));
        let (new, hits) = dragged(drag, sight.from(at), self.size_of(&drag.start), (&across, &down), REACH / sight.scale, held);
        ui.set_cursor_icon(match drag.grip {
            Grip::Side(handle) => cursor(handle, new.degrees),
            Grip::Turn => CursorIcon::Grabbing,
            Grip::Body => CursorIcon::Move,
        });
        let line = Stroke::new(1.0, GLOW);
        if let Some(x) = hits.0 {
            ui.painter().vline(sight.to((x, 0.0)).x, sight.rect.y_range(), line);
        }
        if let Some(y) = hits.1 {
            ui.painter().hline(sight.rect.x_range(), sight.to((0.0, y)).y, line);
        }
        if let Some(layer) = self.project.layer_mut(new.id) {
            *layer = new;
        }
    }

    /// What can be done with a layer, here and in the list of the sources.
    pub(super) fn layer_menu(&mut self, ui: &mut Ui, id: Id) {
        let Some(layer) = self.project.layer(id).cloned() else { return };
        let whole = self.project.whole();
        let (mut place, mut stretch, mut degrees) = (layer.place, layer.stretch, layer.degrees);
        ui.add_enabled_ui(!layer.locked, |ui| {
            if ui.button("Fit to the canvas").clicked() {
                (place, stretch, degrees) = (whole, false, 0.0);
            }
            if ui.button("Stretch to the canvas").clicked() {
                (place, stretch, degrees) = (whole, true, 0.0);
            }
            if ui.button("Original size").clicked()
                && let Some(size) = self.size_of(&layer)
            {
                let left = layer.crop.window(size);
                (place, stretch) = (Room::around(place.centre(), left.w * size.0 as f32, left.h * size.1 as f32), false);
            }
            if ui.button("To the middle").clicked() {
                place = Room::around(whole.centre(), place.w, place.h);
            }
            if ui.button("Turn by a quarter").clicked() {
                degrees = (degrees + 90.0) % 360.0;
            }
        });
        ui.separator();
        let layers = &self.project.scene().layers;
        let (at, last) = (layers.iter().position(|l| l.id == id).unwrap_or(0), layers.len() - 1);
        for (name, to, can) in [("To the front", last, at < last), ("Forward", at + 1, at < last), ("Backward", at.saturating_sub(1), at > 0), ("To the back", 0, at > 0)] {
            if ui.add_enabled(can, egui::Button::new(name)).clicked() {
                self.project.move_layer(id, to);
            }
        }
        ui.separator();
        let (mut visible, mut locked) = (layer.visible, layer.locked);
        if ui.button(if visible { "Hide" } else { "Show" }).clicked() {
            visible = !visible;
        }
        if ui.button(if locked { "Unlock" } else { "Lock" }).clicked() {
            locked = !locked;
        }
        if let Some(layer) = self.project.layer_mut(id) {
            (layer.place, layer.stretch, layer.degrees, layer.visible, layer.locked) = (place, stretch, degrees, visible, locked);
        }
        if ui.add_enabled(!locked, egui::Button::new("Remove")).clicked() {
            self.remove_layer(id);
        }
    }
}

/// The edges that the other layers of the scene have, and the canvas.
fn lines(project: &Project, but: Id, size_of: impl Fn(&Layer) -> Option<Size>) -> (Vec<f32>, Vec<f32>) {
    let others: Vec<Room> = project.scene().layers.iter().filter(|l| l.id != but && l.visible).map(|l| l.drawn(size_of(l)).bounds()).collect();
    let (w, h) = (project.canvas.0 as f32, project.canvas.1 as f32);
    (guides(w, others.iter().map(|b| (b.x, b.w))), guides(h, others.iter().map(|b| (b.y, b.h))))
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
        let id = project.add_input(Source::Color { rgb: [0; 3] }, Room::new(100.0, 100.0, 800.0, 400.0)).unwrap();
        let start = project.layer(id).unwrap().clone();
        let from = match grip {
            Grip::Side(handle) => handle.on(&start.drawn(PICTURE)),
            _ => start.place.centre(),
        };
        Drag { layer: id, grip, start, from }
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
