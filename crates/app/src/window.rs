//! From what the interface library wants drawn to triangles on the graphics card.

use std::collections::HashMap;

use egui::epaint::Primitive;
use egui::{FullOutput, ImageData, TextureId};
use rusty_core::project::Size;
use rusty_win::Result;
use rusty_win::gpu::{Gpu, Picture};
use rusty_win::show::Piece;

/// The letters and shapes that are used again and again.
#[derive(Default)]
pub struct Textures(HashMap<TextureId, Picture>);

impl Textures {
    /// Hands the triangles of `out` to `draw`, with how many pixels a unit is. `pictures` are those that the
    /// window shows by their numbers.
    pub fn draw(&mut self, gpu: &Gpu, ctx: &egui::Context, mut out: FullOutput, size: Size, pictures: &HashMap<u64, Picture>, draw: impl FnOnce(f32, &[Piece<'_>]) -> Result<()>) -> Result<()> {
        for (id, deltas) in std::mem::take(&mut out.textures_delta.set) {
            for delta in deltas {
                let ImageData::Color(image) = &delta.image;
                let (size, pixels) = ((image.width() as u32, image.height() as u32), bytemuck::cast_slice(image.pixels()));
                match (delta.pos, self.0.get(&id)) {
                    (Some([x, y]), Some(picture)) => picture.patch(gpu, (x as u32, y as u32), size, pixels),
                    _ => _ = self.0.insert(id, Picture::from_rgba(gpu, size, pixels)?),
                }
            }
        }
        let scale = out.pixels_per_point;
        let meshes = ctx.tessellate(out.shapes, scale);
        let pieces: Vec<Piece<'_>> = meshes
            .iter()
            .filter_map(|clipped| {
                let Primitive::Mesh(mesh) = &clipped.primitive else { return None };
                let picture = match mesh.texture_id {
                    TextureId::User(id) => pictures.get(&id)?,
                    id => self.0.get(&id)?,
                };
                let r = clipped.clip_rect;
                let pixel = |at: f32, most: u32| (at * scale).round().clamp(0.0, most as f32) as u32;
                let clip = [pixel(r.min.x, size.0), pixel(r.min.y, size.1), pixel(r.max.x, size.0), pixel(r.max.y, size.1)];
                Some(Piece { corners: bytemuck::cast_slice(&mesh.vertices), indices: &mesh.indices, picture, clip })
            })
            .collect();
        let drawn = draw(scale, &pieces);
        for id in std::mem::take(&mut out.textures_delta.free) {
            self.0.remove(&id);
        }
        drawn
    }
}
