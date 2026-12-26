//! Draws Umbercast' own window: triangles with pictures on them, as its interface library makes them.

use std::thread;
use std::time::{Duration, Instant};

use umbercast_core::project::Size;
use wgpu::*;

use crate::compose::begin;
use crate::gpu::{Canvas, Gpu, NUMBERS, PIXELS, Picture, SAMPLER, bind, colours, constant, given};
use crate::{Result, wrong};

/// The colours of a corner are darkened by how much shows through, and mixed as they are: that is how
/// the interface library counts.
const SHADERS: &str = "
struct Window { size: vec2f, opaque: vec2f }
@group(0) @binding(0) var<uniform> window: Window;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var soft: sampler;
struct Corner { @builtin(position) at: vec4f, @location(0) uv: vec2f, @location(1) color: vec4f }
@vertex
fn corner(@location(0) at: vec2f, @location(1) uv: vec2f, @location(2) color: vec4f) -> Corner
{
    return Corner(vec4f(at.x / window.size.x * 2 - 1, 1 - at.y / window.size.y * 2, 0, 1), uv, color);
}
@fragment
fn pixel(c: Corner) -> @location(0) vec4f
{
    // The canvas and the scenes are shown smaller than they are: four places for each point, so that
    // fine lines do not flicker.
    let x = dpdx(c.uv) / 4;
    let y = dpdy(c.uv) / 4;
    if window.opaque.x == 0 {
        return textureSampleLevel(picture, soft, c.uv, 0) * c.color;
    }
    let sum = textureSampleLevel(picture, soft, c.uv + x + y, 0).rgb + textureSampleLevel(picture, soft, c.uv + x - y, 0).rgb
            + textureSampleLevel(picture, soft, c.uv - x + y, 0).rgb + textureSampleLevel(picture, soft, c.uv - x - y, 0).rgb;
    return vec4f(sum / 4, 1) * c.color;
}";

/// How long a corner is in memory: two places of two numbers each, and four bytes of colour.
const CORNER: usize = 20;
/// No display shows more pictures than this, and nothing else holds up a window that moves all the time.
const SOONEST: Duration = Duration::from_millis(6);

/// Triangles that show parts of one picture.
pub struct Piece<'a> {
    /// `CORNER` bytes each.
    pub corners: &'a [u8],
    pub indices: &'a [u32],
    pub picture: &'a Picture,
    /// Nothing is drawn outside: left, top, right, bottom, in pixels.
    pub clip: [u32; 4],
}

/// Draws pieces on whatever it is given.
pub struct Brush {
    gpu: Gpu,
    pipeline: RenderPipeline,
    given: BindGroupLayout,
    smooth: Sampler,
}

/// What a window shows.
pub struct Surface {
    gpu: Gpu,
    surface: wgpu::Surface<'static>,
    how: SurfaceConfiguration,
    shown: Instant,
}

impl Brush {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let device = gpu.device();
        let module = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(SHADERS.into()) });
        let given = given(device, &[NUMBERS, colours(TextureViewDimension::D2), SAMPLER]);
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&given)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: Some(&layout),
            vertex: VertexState {
                module: &module,
                entry_point: Some("corner"),
                compilation_options: Default::default(),
                buffers: &[Some(VertexBufferLayout { array_stride: CORNER as u64, step_mode: VertexStepMode::Vertex, attributes: &vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4] })],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState { module: &module, entry_point: Some("pixel"), compilation_options: Default::default(), targets: &[Some(ColorTargetState { format: PIXELS, blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: ColorWrites::ALL })] }),
            multiview_mask: None,
            cache: None,
        });
        let this = Self { pipeline, given, smooth: gpu.sampler(AddressMode::ClampToEdge), gpu: gpu.clone() };
        gpu.lost().map_or(Ok(this), Err)
    }

    /// `scale`: how many pixels one unit of the corners' places is.
    pub fn paint(&mut self, canvas: &Canvas, background: [f32; 4], scale: f32, pieces: &[Piece<'_>]) -> Result<()> {
        self.paint_on(&canvas.picture.view, canvas.picture.size, background, scale, pieces)
    }

    fn paint_on(&mut self, target: &TextureView, size: Size, background: [f32; 4], scale: f32, pieces: &[Piece<'_>]) -> Result<()> {
        let device = self.gpu.device();
        let corners = self.gpu.buffer(&pieces.iter().flat_map(|p| p.corners).copied().collect::<Vec<_>>(), BufferUsages::VERTEX);
        let indices = self.gpu.buffer(bytemuck::cast_slice(&pieces.iter().flat_map(|p| p.indices).copied().collect::<Vec<_>>()), BufferUsages::INDEX);
        let window = |opaque| [size.0 as f32 / scale, size.1 as f32 / scale, opaque, 0.0];
        let numbers = self.gpu.constants(&[window(0.0), window(1.0)]);
        let mut orders = device.create_command_encoder(&CommandEncoderDescriptor::default());
        {
            let [r, g, b, a] = background.map(f64::from);
            let mut pass = begin(&mut orders, target, Color { r, g, b, a });
            pass.set_pipeline(&self.pipeline);
            pass.set_vertex_buffer(0, corners.slice(..));
            pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
            let (mut first_index, mut first_corner) = (0, 0);
            for piece in pieces {
                let count = piece.indices.len() as u32;
                let [left, top, right, bottom] = piece.clip;
                let (right, bottom) = (right.min(size.0), bottom.min(size.1));
                if right > left && bottom > top && count > 0 {
                    let picture = piece.picture;
                    let group = bind(device, &self.given, &[constant::<[f32; 4]>(&numbers, picture.opaque.into()), BindingResource::TextureView(&picture.view), BindingResource::Sampler(&self.smooth)]);
                    pass.set_scissor_rect(left, top, right - left, bottom - top);
                    pass.set_bind_group(0, &group, &[]);
                    pass.draw_indexed(first_index..first_index + count, first_corner, 0..1);
                }
                first_index += count;
                first_corner += (piece.corners.len() / CORNER) as i32;
            }
        }
        self.gpu.queue().submit([orders.finish()]);
        self.gpu.lost().map_or(Ok(()), Err)
    }
}

impl Surface {
    pub fn new(gpu: &Gpu, window: impl Into<SurfaceTarget<'static>>, size: Size) -> Result<Self> {
        let surface = gpu.instance().create_surface(window).map_err(wrong)?;
        let can = surface.get_capabilities(gpu.adapter());
        let how = surface.get_default_config(gpu.adapter(), size.0.max(1), size.1.max(1)).filter(|_| can.formats.contains(&PIXELS));
        let how = how.ok_or_else(|| wrong("the graphics card cannot show anything in this window"))?;
        // The display takes the newest when it is ready. If it were waited for, all would stand still for as long as a
        // window is hidden.
        let present_mode = if can.present_modes.contains(&PresentMode::Mailbox) { PresentMode::Mailbox } else { PresentMode::Fifo };
        let how = SurfaceConfiguration { format: PIXELS, present_mode, desired_maximum_frame_latency: 1, ..how };
        surface.configure(gpu.device(), &how);
        gpu.lost().map_or_else(|| Ok(Self { gpu: gpu.clone(), surface, how, shown: Instant::now() }), Err)
    }

    pub fn size(&self) -> Size {
        (self.how.width, self.how.height)
    }

    pub fn resize(&mut self, size: Size) -> Result<()> {
        if size != self.size() && size.0 > 0 && size.1 > 0 {
            (self.how.width, self.how.height) = size;
            self.surface.configure(self.gpu.device(), &self.how);
        }
        self.gpu.lost().map_or(Ok(()), Err)
    }

    /// Paints everything, and shows it when the display is ready.
    pub fn draw(&mut self, brush: &mut Brush, background: [f32; 4], scale: f32, pieces: &[Piece<'_>]) -> Result<()> {
        thread::sleep(SOONEST.saturating_sub(self.shown.elapsed()));
        self.shown = Instant::now();
        for _ in 0..2 {
            let (frame, again) = match self.surface.get_current_texture() {
                CurrentSurfaceTexture::Success(frame) => (Some(frame), false),
                CurrentSurfaceTexture::Suboptimal(frame) => (Some(frame), true),
                // Nobody sees it now.
                CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(()),
                CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Validation => (None, true),
            };
            let there = frame.is_some();
            if let Some(frame) = frame {
                let size = (frame.texture.width(), frame.texture.height());
                brush.paint_on(&frame.texture.create_view(&TextureViewDescriptor::default()), size, background, scale, pieces)?;
                self.gpu.queue().present(frame);
            }
            if again {
                self.surface.configure(self.gpu.device(), &self.how);
            }
            if there {
                break;
            }
        }
        self.gpu.lost().map_or(Ok(()), Err)
    }
}

#[cfg(test)]
#[path = "../tests/show.rs"]
mod tests;
