//! Draws layers on a canvas, and canvases for the encoders.

use umbercast_core::geometry::{Point, Rect, Turned};
use umbercast_core::project::Size;
use wgpu::*;

use crate::filter::{Extra, Set};
use crate::gpu::{Canvas, Gpu, NUMBERS, PIXELS, Picture, SAMPLER, bind, colours, constant, given};
use crate::{Result, wrong};

const SHADERS: &str = concat!(include_str!("compose.wgsl"), include_str!("filter.wgsl"));

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Draw {
    corners: [[f32; 4]; 4],
    color: [f32; 4],
    size: [f32; 2],
    flags: [f32; 2],
}

/// The corners of a whole picture on a whole canvas.
const WHOLE: [[f32; 4]; 4] = [[-1.0, 1.0, 0.0, 0.0], [1.0, 1.0, 1.0, 0.0], [-1.0, -1.0, 0.0, 1.0], [1.0, -1.0, 1.0, 1.0]];

pub struct Composer {
    pub(crate) gpu: Gpu,
    layer: RenderPipeline,
    brightness: RenderPipeline,
    colours: RenderPipeline,
    change: RenderPipeline,
    cross: RenderPipeline,
    join: RenderPipeline,
    /// What each drawing is given; what filters and transitions are besides, and what decoded pictures are.
    given: [BindGroupLayout; 3],
    smooth: Sampler,
    around: Sampler,
    /// Where there is no picture, and where there is no table.
    nothing: TextureView,
    no_table: TextureView,
}

/// What a filter or a transition does.
pub(crate) enum Work {
    Change,
    Cross,
}

/// What a layer shows.
pub enum Fill<'a> {
    /// A part of a picture, from 0 to 1.
    Picture(&'a Picture, Rect),
    Color([u8; 3]),
}

/// With what is drawn, on which picture, and what of it.
type Pass<'a> = (&'a RenderPipeline, &'a Picture, &'a [(Draw, &'a TextureView)]);

impl Composer {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let device = gpu.device();
        let module = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(SHADERS.into()) });
        let flat = colours(TextureViewDimension::D2);
        let given = [given(device, &[NUMBERS, flat, SAMPLER]), given(device, &[NUMBERS, flat, colours(TextureViewDimension::D3), SAMPLER]), given(device, &[flat, flat])];
        let layout = |groups: &[Option<&BindGroupLayout>]| device.create_pipeline_layout(&PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 });
        let (few, all, planes) = (layout(&[Some(&given[0])]), layout(&[Some(&given[0]), Some(&given[1])]), layout(&[Some(&given[0]), Some(&given[2])]));
        let pipeline = |name, layout, format, blend| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(layout),
                vertex: VertexState { module: &module, entry_point: Some("quad"), compilation_options: Default::default(), buffers: &[] },
                // Both sides of a picture are drawn: turned over, it has its corners the other way round.
                primitive: PrimitiveState { topology: PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState { module: &module, entry_point: Some(name), compilation_options: Default::default(), targets: &[Some(ColorTargetState { format, blend, write_mask: ColorWrites::ALL })] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let this = Self {
            // Its colours are darkened by how much shows through already.
            layer: pipeline("layer", &few, PIXELS, Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING)),
            brightness: pipeline("brightness", &few, TextureFormat::R8Unorm, None),
            colours: pipeline("colours", &few, TextureFormat::Rg8Unorm, None),
            change: pipeline("change", &all, PIXELS, None),
            cross: pipeline("cross_over", &all, PIXELS, None),
            join: pipeline("join", &planes, PIXELS, None),
            smooth: gpu.sampler(AddressMode::ClampToEdge),
            around: gpu.sampler(AddressMode::Repeat),
            nothing: gpu.texture((1, 1), PIXELS)?,
            no_table: crate::gpu::Table::new(gpu, 1, &[0; 4])?.view,
            given,
            gpu: gpu.clone(),
        };
        gpu.lost().map_or(Ok(this), Err)
    }

    /// Draws `layers`, the lowest first, on `canvas`, which shows a scene of the size `scene`. Each has its
    /// corners there, top left first and on around it, and how much of it is seen.
    pub fn paint<'a>(&self, canvas: &Canvas, scene: Size, layers: impl Iterator<Item = (Fill<'a>, impl Into<[Point; 4]>, f32)>) -> Result<()> {
        let draws: Vec<(Draw, &TextureView)> = layers
            .map(|(fill, place, opacity)| {
                let corners = place.into().map(|(x, y)| [x / scene.0 as f32 * 2.0 - 1.0, 1.0 - y / scene.1 as f32 * 2.0]);
                let (part, mut draw, view) = match fill {
                    Fill::Picture(picture, part) => (part, Draw { corners: WHOLE, color: [0.0, 0.0, 0.0, opacity], size: [picture.size.0 as f32, picture.size.1 as f32], flags: [1.0, f32::from(u8::from(picture.opaque))] }, &picture.view),
                    Fill::Color(rgb) => {
                        let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
                        (Rect::default(), Draw { corners: WHOLE, color: [r, g, b, opacity], size: [1.0; 2], flags: [0.0; 2] }, &self.nothing)
                    }
                };
                let (left, top, right, bottom) = (part.x, part.y, part.x + part.w, part.y + part.h);
                let uv = [[left, top], [right, top], [left, bottom], [right, bottom]];
                // Around the picture in the one, line by line in the other.
                for (n, corner) in [0, 1, 3, 2].into_iter().enumerate() {
                    draw.corners[n] = [corners[corner][0], corners[corner][1], uv[n][0], uv[n][1]];
                }
                (draw, view)
            })
            .collect();
        self.run(&[(&self.layer, &canvas.picture, &draws)], None)
    }

    /// Draws all of `from` on all of `to`, whatever their sizes.
    pub fn scale(&self, from: &Picture, to: &Canvas) -> Result<()> {
        let whole = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
        self.paint(to, (1, 1), std::iter::once((Fill::Picture(from, whole.rect), whole, 1.0)))
    }

    /// Puts `from` in the colours of an encoder's picture of the same size.
    pub fn convert(&self, from: &Picture, to: &Nv12) -> Result<()> {
        let draws = [(all_of(from), &from.view)];
        self.run(&[(&self.brightness, &to.brightness, &draws), (&self.colours, &to.colours, &draws)], None)
    }

    /// Draws a decoded picture: its brightness, its colours, and how opaque it is, if that is not all of it.
    pub(crate) fn join(&self, brightness: &TextureView, colours: &TextureView, solid: Option<&TextureView>, to: &Canvas) -> Result<()> {
        let size = to.picture.size;
        let draw = Draw { corners: WHOLE, color: [1.0; 4], size: [size.0 as f32, size.1 as f32], flags: [1.0, f32::from(u8::from(solid.is_none()))] };
        let more = bind(self.gpu.device(), &self.given[2], &[BindingResource::TextureView(colours), BindingResource::TextureView(solid.unwrap_or(&self.nothing))]);
        self.run(&[(&self.join, &to.picture, &[(draw, brightness)])], Some(&more))
    }

    /// Draws all of `from` on all of `to`, instead of what was there, and does this to it with `extra`.
    pub(crate) fn work(&self, work: Work, set: &Set, from: &Picture, extra: Option<&Extra>, to: &Canvas) -> Result<()> {
        let (other, table) = match extra {
            Some(Extra::Picture(p)) => (&p.view, &self.no_table),
            Some(Extra::Table(t)) => (&self.nothing, &t.view),
            None => (&self.nothing, &self.no_table),
        };
        let set = self.gpu.constants(&[*set]);
        let more = bind(self.gpu.device(), &self.given[1], &[constant::<Set>(&set, 0), BindingResource::TextureView(other), BindingResource::TextureView(table), BindingResource::Sampler(&self.around)]);
        let pipeline = if let Work::Change = work { &self.change } else { &self.cross };
        self.run(&[(pipeline, &to.picture, &[(all_of(from), &from.view)])], Some(&more))
    }

    /// Draws on one picture after another.
    fn run(&self, passes: &[Pass], more: Option<&BindGroup>) -> Result<()> {
        let device = self.gpu.device();
        let mut orders = device.create_command_encoder(&CommandEncoderDescriptor::default());
        for (pipeline, on, draws) in passes {
            let numbers = self.gpu.constants(&draws.iter().map(|(draw, _)| *draw).collect::<Vec<_>>());
            let groups: Vec<_> = draws.iter().enumerate().map(|(n, (_, view))| bind(device, &self.given[0], &[constant::<Draw>(&numbers, n), BindingResource::TextureView(view), BindingResource::Sampler(&self.smooth)])).collect();
            let mut pass = begin(&mut orders, &on.view, Color { r: 0.0, g: 0.0, b: 0.0, a: f64::from(u8::from(on.opaque)) });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(1, more, &[]);
            for group in &groups {
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..4, 0..1);
            }
        }
        self.gpu.queue().submit([orders.finish()]);
        self.gpu.lost().map_or(Ok(()), Err)
    }
}

fn all_of(from: &Picture) -> Draw {
    Draw { corners: WHOLE, color: [1.0; 4], size: [from.size.0 as f32, from.size.1 as f32], flags: [1.0, f32::from(u8::from(from.opaque))] }
}

/// Drawing on `view`, all of which has this colour at first.
pub(crate) fn begin<'a>(orders: &'a mut CommandEncoder, view: &TextureView, background: Color) -> RenderPass<'a> {
    let on = RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: Operations { load: LoadOp::Clear(background), store: StoreOp::Store } };
    orders.begin_render_pass(&RenderPassDescriptor { color_attachments: &[Some(on)], ..Default::default() })
}

/// A picture as encoders take it: the brightness of each pixel, and a colour for two by two.
pub struct Nv12 {
    brightness: Picture,
    colours: Picture,
}

impl Nv12 {
    pub fn new(gpu: &Gpu, size: Size) -> Result<Self> {
        if size.0 % 2 + size.1 % 2 != 0 {
            return Err(wrong("the width and the height of a video are even"));
        }
        let half = (size.0 / 2, size.1 / 2);
        Ok(Self { brightness: Picture::of(gpu.texture(size, TextureFormat::R8Unorm)?, size, true), colours: Picture::of(gpu.texture(half, TextureFormat::Rg8Unorm)?, half, true) })
    }

    /// Writes it out, its rows without gaps: first the brightness, then the colours.
    pub(crate) fn read(&self, gpu: &Gpu, into: &mut [u8]) -> Result<()> {
        let wide = self.brightness.size.0 as usize;
        let mut to = into.chunks_exact_mut(wide);
        gpu.rows(&[self.brightness.view.texture(), self.colours.view.texture()], wide, |row| _ = to.next().map(|to| to.copy_from_slice(row)))
    }
}

#[cfg(test)]
#[path = "../tests/compose.rs"]
mod tests;
