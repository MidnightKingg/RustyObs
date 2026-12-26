//! Layers that are moved as one, and scenes in scenes.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::geometry::{Point, Rect, Turned};
use crate::project::{Crop, Id, Input, Layer, Project, Scene, Size, Source};

/// How deep scenes are looked for in each other. They never go in a circle, but could be many.
const DEEPEST: usize = 16;

/// What a group holds. Its layers have their places in it, not on the canvas.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Group {
    pub size: Size,
    /// The lowest first.
    pub layers: Vec<Layer>,
}

/// Where the scenes and the groups that are in a scene are looked up.
#[derive(Clone, Copy)]
pub struct Within<'a> {
    pub inputs: &'a [Input],
    pub scenes: &'a [Scene],
}

/// What is in an input that has layers of its own.
pub enum Inner<'a> {
    Scene(&'a Scene),
    Group(&'a Group),
}

impl<'a> Inner<'a> {
    pub fn layers(&self) -> &'a [Layer] {
        match self {
            Self::Scene(scene) => &scene.layers,
            Self::Group(group) => &group.layers,
        }
    }
}

impl<'a> Within<'a> {
    pub fn inner(&self, input: Id) -> Option<Inner<'a>> {
        match &self.inputs.iter().find(|i| i.id == input)?.source {
            Source::Group(group) => Some(Inner::Group(group)),
            Source::Scene { scene } => self.scenes.iter().find(|s| s.id == *scene).map(Inner::Scene),
            _ => None,
        }
    }

    /// Calls `with` for each layer and for those in it. It says whether to look into the layer.
    pub fn each(&self, layers: &'a [Layer], with: &mut dyn FnMut(&'a Layer) -> bool) {
        self.deeper(layers, with, 0);
    }

    fn deeper(&self, layers: &'a [Layer], with: &mut dyn FnMut(&'a Layer) -> bool, deep: usize) {
        for layer in layers {
            if with(layer) && deep < DEEPEST
                && let Some(inner) = self.inner(layer.input)
            {
                self.deeper(inner.layers(), with, deep + 1);
            }
        }
    }

    /// Whether an input is seen, or heard, in these layers.
    pub fn shows(&self, layers: &'a [Layer], input: Id) -> bool {
        let mut there = false;
        self.each(layers, &mut |layer| {
            there |= layer.visible && layer.input == input;
            layer.visible && !there
        });
        there
    }

    /// Whether the scene `to` is in the scene `from`, or is the same.
    fn leads(&self, from: Id, to: Id, seen: &mut HashSet<Id>) -> bool {
        // One that was looked at already leads nowhere new.
        from == to || seen.insert(from) && {
            let layers = self.scenes.iter().filter(|s| s.id == from).flat_map(|s| &s.layers);
            let inner = layers.flat_map(|l| match self.inner(l.input) {
                Some(Inner::Group(group)) => group.layers.iter().map(|l| l.input).collect(),
                _ => vec![l.input],
            });
            inner.filter_map(|id| if let Some(Inner::Scene(scene)) = self.inner(id) { Some(scene.id) } else { None }).any(|next| self.leads(next, to, seen))
        }
    }
}

/// How the inside of a group is seen on the canvas.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Lens {
    on: Turned,
    part: Rect,
    size: Size,
}

impl Lens {
    pub fn of(group: &Group, layer: &Layer) -> Self {
        Self { on: layer.drawn(Some(group.size)), part: layer.window(group.size), size: group.size }
    }

    /// Where a point of the group is on the canvas.
    pub fn out(&self, (x, y): Point) -> Point {
        let (u, v) = (x / self.size.0 as f32, y / self.size.1 as f32);
        self.on.at((u - self.part.x) / self.part.w, (v - self.part.y) / self.part.h)
    }

    pub fn back(&self, to: Point) -> Point {
        let (u, v) = self.on.along(to);
        ((u * self.part.w + self.part.x) * self.size.0 as f32, (v * self.part.h + self.part.y) * self.size.1 as f32)
    }

    /// How much larger things are on the canvas. Turned over, it is below zero.
    pub fn scale(&self) -> (f32, f32) {
        (self.on.rect.w / (self.part.w * self.size.0 as f32), self.on.rect.h / (self.part.h * self.size.1 as f32))
    }

    pub fn degrees(&self) -> f32 {
        self.on.degrees
    }

    /// Puts a layer of the group where it is seen on the canvas, or the other way round.
    pub fn carry(&self, layer: &mut Layer, out: bool) {
        let (across, down) = self.scale();
        let (centre, (w, h)) = (layer.place.centre(), (layer.place.w, layer.place.h));
        let (centre, by) = if out { (self.out(centre), (across.abs(), down.abs())) } else { (self.back(centre), (1.0 / across.abs(), 1.0 / down.abs())) };
        // One that lies on its side gets wider where the group gets higher.
        let by = if (layer.degrees / 90.0).round() as i64 % 2 == 0 { by } else { (by.1, by.0) };
        layer.place = Rect::around(centre, (w * by.0).max(1.0), (h * by.1).max(1.0));
        let over = (across < 0.0) != (down < 0.0);
        let turned = if out { layer.degrees } else { layer.degrees - self.on.degrees };
        layer.degrees = (if over { -turned } else { turned } + if out { self.on.degrees } else { 0.0 }).rem_euclid(360.0);
        (layer.flip.0, layer.flip.1) = (layer.flip.0 ^ (across < 0.0), layer.flip.1 ^ (down < 0.0));
    }
}

impl Project {
    pub fn within(&self) -> Within<'_> {
        Within { inputs: &self.inputs, scenes: &self.scenes }
    }

    /// Whether the scene that is on can be given this scene: not if it is in it already the other way round.
    pub fn can_hold(&self, scene: Id) -> bool {
        self.scenes.iter().any(|s| s.id == scene) && !self.within().leads(scene, self.scene().id, &mut HashSet::new())
    }

    /// Whether the scene that is on can be given this.
    pub fn can_show(&self, source: &Source) -> bool {
        match source {
            Source::Scene { scene } => self.can_hold(*scene),
            Source::Group(group) => group.layers.iter().filter_map(|l| self.input(l.input)).all(|i| self.can_show(&i.source)),
            _ => true,
        }
    }

    pub fn group(&self, input: Id) -> Option<&Group> {
        if let Source::Group(group) = &self.input(input)?.source { Some(group) } else { None }
    }

    pub fn group_mut(&mut self, input: Id) -> Option<&mut Group> {
        if let Source::Group(group) = &mut self.input_mut(input)?.source { Some(group) } else { None }
    }

    /// All layers of all scenes and groups.
    pub fn all_layers(&self) -> impl Iterator<Item = &Layer> {
        let grouped = self.inputs.iter().filter_map(|i| if let Source::Group(g) = &i.source { Some(&g.layers) } else { None });
        self.scenes.iter().map(|s| &s.layers).chain(grouped).flatten()
    }

    pub fn all_layers_mut(&mut self) -> impl Iterator<Item = &mut Layer> {
        let grouped = self.inputs.iter_mut().filter_map(|i| if let Source::Group(g) = &mut i.source { Some(&mut g.layers) } else { None });
        self.scenes.iter_mut().map(|s| &mut s.layers).chain(grouped).flatten()
    }

    /// The layer of the scene that is on that shows the group in which this one is.
    pub fn holder(&self, member: Id) -> Option<&Layer> {
        self.scene().layers.iter().find(|l| self.group(l.input).is_some_and(|g| g.layers.iter().any(|m| m.id == member)))
    }

    /// How the group of this layer is seen, if it is in one.
    pub fn lens(&self, member: Id) -> Option<Lens> {
        let holder = self.holder(member)?;
        Some(Lens::of(self.group(holder.input)?, holder))
    }

    /// The layers among which this one is: those of the scene that is on, or of a group in it.
    pub fn beside(&self, layer: Id) -> &[Layer] {
        match self.holder(layer).and_then(|h| self.group(h.input)) {
            Some(group) => &group.layers,
            None => &self.scene().layers,
        }
    }

    pub(crate) fn beside_mut(&mut self, layer: Id) -> &mut Vec<Layer> {
        match self.holder(layer).map(|h| h.input) {
            Some(input) => &mut self.group_mut(input).expect("it holds the layer").layers,
            None => &mut self.scene_mut().layers,
        }
    }

    /// Whether a layer can be in a group: groups are in no other group.
    pub fn can_be_grouped(&self, layer: Id) -> bool {
        self.scene().layers.iter().any(|l| l.id == layer && self.group(l.input).is_none())
    }

    /// Makes a group of these layers of the scene that is on, where the highest of them is. Returns its layer.
    pub fn make_group(&mut self, members: &[Id]) -> Id {
        let whole = self.whole();
        let id = self.add_input(Source::Group(Group { size: self.canvas, layers: Vec::new() }), whole);
        let members: Vec<Id> = members.iter().copied().filter(|m| self.can_be_grouped(*m)).collect();
        let highest = self.scene().layers.iter().rposition(|l| members.contains(&l.id));
        if let Some(at) = highest {
            self.move_layer(id, at + 1);
        }
        let there: Vec<Id> = self.scene().layers.iter().map(|l| l.id).filter(|l| members.contains(l)).collect();
        there.into_iter().for_each(|member| self.put_in(member, id, usize::MAX));
        id
    }

    /// Puts a layer directly above another one, or below all, in the group that `holder` shows or in the scene
    /// itself. It is seen where it was.
    pub fn put(&mut self, layer: Id, holder: Option<Id>, above: Option<Id>) {
        let holder = holder.filter(|h| *h != layer && self.scene().layers.iter().any(|l| l.id == *h));
        let from = self.holder(layer).map(|h| h.id);
        if above == Some(layer) || from != holder && holder.is_some() && from.is_none() && !self.can_be_grouped(layer) {
            return;
        }
        if from != holder {
            if from.is_some() {
                self.take_out(layer, usize::MAX);
            }
            if let Some(holder) = holder {
                self.put_in(layer, holder, usize::MAX);
            }
        }
        let others: Vec<Id> = self.beside(layer).iter().map(|l| l.id).filter(|l| *l != layer).collect();
        let at = above.and_then(|a| others.iter().position(|l| *l == a)).map_or(0, |at| at + 1);
        self.move_layer(layer, at);
    }

    /// Puts a layer of the scene that is on into a group in it, `at` so many layers from the bottom, and
    /// leaves it where it is seen.
    fn put_in(&mut self, layer: Id, holder: Id, at: usize) {
        if !self.can_be_grouped(layer) {
            return;
        }
        let (canvas, whole) = (self.canvas, self.whole());
        let Some(input) = self.layer(holder).map(|l| l.input) else { return };
        let Some(group) = self.group_mut(input) else { return };
        if group.layers.is_empty() {
            // It has no size yet: as large as the canvas, until its size is made to fit.
            group.size = canvas;
            let frame = self.layer_mut(holder).expect("it is there");
            (frame.place, frame.degrees, frame.crop, frame.flip, frame.stretch) = (whole, 0.0, Crop::default(), (false, false), false);
        }
        let Some(lens) = self.layer(holder).and_then(|h| Some(Lens::of(self.group(input)?, h))) else { return };
        let layers = &mut self.scene_mut().layers;
        let Some(from) = layers.iter().position(|l| l.id == layer) else { return };
        let mut one = layers.remove(from);
        lens.carry(&mut one, false);
        let group = self.group_mut(input).expect("it was there");
        group.layers.insert(at.min(group.layers.len()), one);
    }

    /// Takes a layer out of its group, to `at` in the scene, and leaves it where it is seen.
    fn take_out(&mut self, layer: Id, at: usize) {
        let (Some(lens), Some(input)) = (self.lens(layer), self.holder(layer).map(|h| h.input)) else { return };
        let group = self.group_mut(input).expect("it holds the layer");
        let from = group.layers.iter().position(|l| l.id == layer).expect("it is in it");
        let mut one = group.layers.remove(from);
        lens.carry(&mut one, true);
        let layers = &mut self.scene_mut().layers;
        layers.insert(at.min(layers.len()), one);
    }

    /// Takes everything out of a group, and the group away.
    pub fn ungroup(&mut self, holder: Id) {
        let Some(input) = self.layer(holder).map(|l| l.input) else { return };
        let members: Vec<Id> = self.group(input).into_iter().flat_map(|g| &g.layers).map(|l| l.id).collect();
        let at = self.scene().layers.iter().position(|l| l.id == holder).unwrap_or(0);
        for (n, member) in members.into_iter().enumerate() {
            self.take_out(member, at + n);
        }
        self.remove_layer(holder);
    }

    /// Makes each group as large as what is in it, which stays where it is seen. `size_of` is how large the
    /// picture of an input is; if that is not known, its layer is as large as its place.
    pub fn fit_groups(&mut self, size_of: impl Fn(&Input) -> Option<Size>) {
        let groups: Vec<Id> = self.inputs.iter().filter(|i| matches!(i.source, Source::Group(_))).map(|i| i.id).collect();
        for id in groups {
            let group = self.group(id).expect("it is one");
            let mut reach: Option<(f32, f32, f32, f32)> = None;
            for layer in &group.layers {
                let Some(input) = self.input(layer.input).filter(|i| !i.source.is_sound()) else { continue };
                let b = layer.drawn(size_of(input)).bounds();
                let (l, t, r, u) = reach.unwrap_or((b.x, b.y, b.x + b.w, b.y + b.h));
                reach = Some((l.min(b.x), t.min(b.y), r.max(b.x + b.w), u.max(b.y + b.h)));
            }
            let Some((left, top, right, bottom)) = reach else { continue };
            // A hair beyond a pixel does not make it a pixel larger.
            let (left, top, right, bottom) = ((left + 0.01).floor(), (top + 0.01).floor(), (right - 0.01).ceil(), (bottom - 0.01).ceil());
            let size = (((right - left).max(1.0) as u32).min(16_384), ((bottom - top).max(1.0) as u32).min(16_384));
            if (left, top) == (0.0, 0.0) && size == group.size {
                continue;
            }
            let old = group.clone();
            for layer in self.scenes.iter_mut().flat_map(|s| &mut s.layers).filter(|l| l.input == id) {
                refit(layer, &old, (left, top), size);
            }
            let group = self.group_mut(id).expect("it is one");
            group.size = size;
            group.layers.iter_mut().for_each(|l| (l.place.x, l.place.y) = (l.place.x - left, l.place.y - top));
        }
    }

    /// Takes out scenes that lead to themselves, and groups in groups.
    pub(crate) fn mend_inner(&mut self) {
        let grouped: Vec<Id> = self.inputs.iter().filter(|i| matches!(i.source, Source::Group(_))).map(|i| i.id).collect();
        let Self { inputs, scenes, .. } = self;
        for group in inputs.iter_mut().filter_map(|i| if let Source::Group(g) = &mut i.source { Some(g) } else { None }) {
            group.size = (group.size.0.clamp(1, 16_384), group.size.1.clamp(1, 16_384));
            group.layers.retain(|l| !grouped.contains(&l.input));
        }
        let known: Vec<Id> = scenes.iter().map(|s| s.id).collect();
        let lost = |i: &Input| matches!(i.source, Source::Scene { scene } if !known.contains(&scene));
        let gone: Vec<Id> = inputs.iter().filter(|i| lost(i)).map(|i| i.id).collect();
        gone.into_iter().for_each(|id| self.remove_input(id));
        loop {
            let circle = self.inputs.iter().find(|i| {
                let Source::Scene { scene } = i.source else { return false };
                // From what it shows back to where it is.
                self.scenes.iter().any(|s| self.within().holds(&s.layers, i.id) && self.within().leads(scene, s.id, &mut HashSet::new()))
            });
            let Some(id) = circle.map(|i| i.id) else { return };
            self.remove_input(id);
        }
    }
}

impl Within<'_> {
    /// Whether an input is among these layers or in a group among them.
    fn holds(&self, layers: &[Layer], input: Id) -> bool {
        layers.iter().any(|l| l.input == input || matches!(self.inner(l.input), Some(Inner::Group(g)) if g.layers.iter().any(|m| m.input == input)))
    }
}

/// Gives a layer that shows a group the place it needs when the group begins at `from` and is `size` large.
fn refit(layer: &mut Layer, old: &Group, from: Point, size: Size) {
    // What is cut off is cut off at the same place, as far as it is there.
    let lens = Lens::of(old, &Layer { crop: Crop::default(), ..layer.clone() });
    let whole = {
        // Without the crop, the picture would be larger than its place by what is cut off.
        let (drawn, part) = (layer.drawn(Some(old.size)), layer.crop.window(old.size));
        let (w, h) = (drawn.rect.w / part.w, drawn.rect.h / part.h);
        let middle = Turned { rect: drawn.rect, degrees: drawn.degrees }.at((0.5 - part.x) / part.w, (0.5 - part.y) / part.h);
        Lens { on: Turned { rect: Rect::around(middle, w, h), degrees: drawn.degrees }, part: lens.part, size: old.size }
    };
    let (across, down) = whole.scale();
    let centre = whole.out((from.0 + size.0 as f32 / 2.0, from.1 + size.1 as f32 / 2.0));
    let new = Turned { rect: Rect::around(centre, size.0 as f32 * across.abs(), size.1 as f32 * down.abs()), degrees: layer.degrees };
    let part = layer.crop.window(size);
    layer.place = Rect::around(new.at(part.x + part.w / 2.0, part.y + part.h / 2.0), new.rect.w * part.w, new.rect.h * part.h);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Point, b: Point) {
        assert!((a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05, "{a:?} is not {b:?}");
    }

    fn color() -> Source {
        Source::Color { rgb: [1; 3], seen: 1.0 }
    }

    /// Two boxes, and where their corners are on the canvas.
    fn two() -> (Project, Id, Id) {
        let mut p = Project::new((1920, 1080));
        let one = p.add_input(color(), Rect::new(100.0, 100.0, 300.0, 200.0));
        let two = p.add_input(color(), Rect::new(500.0, 250.0, 100.0, 400.0));
        p.layer_mut(two).unwrap().degrees = 90.0;
        (p, one, two)
    }

    fn seen(p: &Project, id: Id) -> [Point; 4] {
        let corners = p.layer(id).unwrap().drawn(None).corners();
        p.lens(id).map_or(corners, |lens| corners.map(|c| lens.out(c)))
    }

    #[test]
    fn a_group_is_as_large_as_what_is_in_it_and_moves_nothing() {
        let (mut p, one, two) = two();
        let before = [seen(&p, one), seen(&p, two)];
        p.add_input(color(), Rect::new(0.0, 0.0, 10.0, 10.0));
        let holder = p.make_group(&[two, one]);
        p.fit_groups(|_| None);
        assert_eq!((p.scene().layers.len(), p.scene().layers[0].id), (2, holder));
        let input = p.layer(holder).unwrap().input;
        let place = p.layer(holder).unwrap().place;
        assert_eq!(p.group(input).unwrap().size, (650, 400));
        near((place.x, place.y), (100.0, 100.0));
        near((place.w, place.h), (650.0, 400.0));
        let same = |p: &Project| [one, two].iter().zip(&before).for_each(|(id, was)| seen(p, *id).into_iter().zip(*was).for_each(|(a, b)| near(a, b)));
        same(&p);
        // Whatever is done to the group, what is in it stays where it is seen when its size changes.
        let frame = p.layer_mut(holder).unwrap();
        (frame.place, frame.degrees, frame.flip.0, frame.stretch) = (Rect::new(300.0, 200.0, 700.0, 300.0), 30.0, true, true);
        frame.crop = Crop { left: 20, bottom: 10, ..Crop::default() };
        let other = seen(&p, two);
        p.layer_mut(one).unwrap().place = Rect::new(-50.0, 40.0, 30.0, 30.0);
        let moved = seen(&p, one);
        p.fit_groups(|_| None);
        assert_eq!(p.group(input).unwrap().size, (700, 360));
        seen(&p, two).into_iter().zip(other).for_each(|(a, b)| near(a, b));
        seen(&p, one).into_iter().zip(moved).for_each(|(a, b)| near(a, b));
        let point = (123.0, 45.0);
        near(p.lens(one).unwrap().back(p.lens(one).unwrap().out(point)), point);
    }

    #[test]
    fn what_leaves_a_group_stays_where_it_is_seen() {
        let (mut p, one, two) = two();
        let holder = p.make_group(&[one, two]);
        p.fit_groups(|_| None);
        let frame = p.layer_mut(holder).unwrap();
        (frame.place, frame.degrees, frame.flip.1) = (Rect::new(300.0, 200.0, 1300.0, 800.0), 20.0, true);
        let before = [seen(&p, one), seen(&p, two)];
        p.ungroup(holder);
        assert_eq!((p.scene().layers.iter().map(|l| l.id).collect::<Vec<_>>(), p.inputs.len()), (vec![one, two], 2));
        for (id, was) in [one, two].into_iter().zip(before) {
            // Mirrored, the corners go round the other way.
            let mut now = seen(&p, id);
            now.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut was = was;
            was.sort_by(|a, b| a.0.total_cmp(&b.0));
            now.into_iter().zip(was).for_each(|(a, b)| near(a, b));
        }
    }

    #[test]
    fn layers_are_put_above_others_in_and_out_of_groups() {
        let (mut p, one, two) = two();
        let three = p.add_input(color(), Rect::new(0.0, 0.0, 10.0, 10.0));
        let holder = p.make_group(&[one]);
        p.put(three, Some(holder), Some(one));
        p.put(two, Some(holder), None);
        let ids = |layers: &[Layer]| layers.iter().map(|l| l.id).collect::<Vec<_>>();
        assert_eq!((ids(&p.scene().layers), ids(p.beside(one))), (vec![holder], vec![two, one, three]));
        p.put(one, None, Some(holder));
        p.put(two, None, None);
        p.put(three, Some(holder), Some(three));
        assert_eq!((ids(&p.scene().layers), ids(p.beside(three))), (vec![two, holder, one], vec![three]));
        let other = p.make_group(&[one]);
        p.put(holder, Some(other), None);
        p.put(three, Some(other), Some(one));
        p.put(holder, None, Some(holder));
        assert_eq!((ids(&p.scene().layers), ids(p.beside(one))), (vec![two, holder, other], vec![one, three]), "no group is in another");
    }

    #[test]
    fn a_text_that_gets_longer_keeps_the_size_of_its_letters() {
        use crate::source::Align::{End, Middle, Start};
        let (mut p, one, _) = two();
        p.layer_mut(one).unwrap().place = Rect::new(100.0, 100.0, 200.0, 50.0);
        let place = |to| p.layer(one).unwrap().grown((100, 25), (150, 50), to).place;
        assert_eq!(place((Start, Start)), Rect::new(100.0, 100.0, 300.0, 100.0));
        assert_eq!(place((End, Middle)), Rect::new(0.0, 75.0, 300.0, 100.0));
        let text = p.add_input(Source::Text(crate::project::Text { file: Some("a.txt".into()), across: End, ..Default::default() }), Rect::new(100.0, 100.0, 200.0, 50.0));
        p.follow_texts(|_| Some((100, 25)));
        p.follow_texts(|_| Some((50, 25)));
        assert_eq!(p.layer(text).unwrap().place, Rect::new(200.0, 100.0, 100.0, 50.0));
        assert_eq!(p.layer(one).unwrap().grown((100, 25), (150, 50), (Start, Start)).grown((150, 50), (100, 25), (Start, Start)).place, Rect::new(100.0, 100.0, 200.0, 50.0));
    }

    #[test]
    fn what_is_in_a_group_stays_as_long_as_the_group() {
        let (mut p, one, two) = two();
        let holder = p.make_group(&[one, two]);
        assert!(!p.can_be_grouped(holder) && !p.can_be_grouped(one) && p.holder(one).unwrap().id == holder);
        p.remove_layer(two);
        assert_eq!((p.inputs.len(), p.beside(one).len()), (2, 1));
        let (layer, input) = (p.layer(holder).unwrap().clone(), p.inputs[1].clone());
        let copy = p.paste(&layer, &input, true).unwrap();
        let ids: Vec<Id> = p.all_layers().map(|l| l.id).collect();
        assert_eq!(ids.len(), ids.iter().collect::<std::collections::HashSet<_>>().len(), "{ids:?}");
        assert_eq!((p.inputs.len(), Project::parse(&serde_json::to_vec(&p).unwrap()).unwrap()), (3, p.clone()));
        p.remove_layer(holder);
        assert_eq!(p.inputs.len(), 2);
        p.remove_layer(copy);
        assert!(p.inputs.is_empty(), "{:?}", p.inputs);
    }

    #[test]
    fn scenes_are_in_scenes_but_never_in_themselves() {
        let (mut p, one, _) = two();
        let (first, input) = (p.current, p.layer(one).unwrap().input);
        let second = p.add_scene();
        assert!(p.can_hold(first) && !p.can_hold(second));
        let nested = p.add_input(Source::Scene { scene: first }, p.whole());
        let sound = p.add_input(Source::Microphone { device: None }, p.whole());
        let mic = p.layer(sound).unwrap().input;
        assert!(p.within().shows(&p.scene().layers, input));
        p.layer_mut(nested).unwrap().visible = false;
        assert!(!p.within().shows(&p.scene().layers, input));
        let (layer, holder) = (p.layer(nested).unwrap().clone(), p.input(p.layer(nested).unwrap().input).unwrap().clone());
        p.current = first;
        assert!(p.paste(&layer, &holder, true).is_none() && !p.can_hold(second) && !p.within().shows(&p.scene().layers, mic));
        // By hand in a file it can go in a circle.
        let good = p.clone();
        p.add_input(Source::Scene { scene: second }, p.whole());
        let mended = Project::parse(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(mended.inputs.iter().filter(|i| matches!(i.source, Source::Scene { .. })).count(), 1);
        let mut p = good;
        p.remove_scene(first);
        assert_eq!((p.inputs.len(), p.scene().layers.len()), (1, 1), "a scene that is gone is in no other");
    }
}
