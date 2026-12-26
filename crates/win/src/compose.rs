//! Draws layers on a canvas, and canvases for the encoders.

use umbercast_core::geometry::{Point, Rect, Turned};
use umbercast_core::project::Size;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Error, Result};

use crate::filter::{Extra, Set};
use crate::gpu::{Canvas, Constants, Gpu, Picture, Stage, bytes, compile, over};

const SHADERS: &str = include_str!("compose.hlsl");
const FILTERS: &str = include_str!("filter.hlsl");

#[repr(C)]
#[derive(Clone, Copy)]
struct Draw {
    corners: [[f32; 4]; 4],
    color: [f32; 4],
    size: [f32; 2],
    flags: [f32; 2],
}

pub struct Composer {
    pub(crate) gpu: Gpu,
    quad: ID3D11VertexShader,
    layer: ID3D11PixelShader,
    brightness: ID3D11PixelShader,
    colours: ID3D11PixelShader,
    join: ID3D11PixelShader,
    smooth: ID3D11SamplerState,
    blend: ID3D11BlendState,
    /// Both sides of a picture are drawn: turned over, it has its corners the other way round.
    raster: ID3D11RasterizerState,
    draw: Constants<Draw>,
    change: ID3D11PixelShader,
    cross: ID3D11PixelShader,
    around: ID3D11SamplerState,
    set: Constants<Set>,
}

/// What a filter or a transition does.
pub(crate) enum Work {
    Change,
    Cross,
}

unsafe impl Send for Composer {}
// All that is drawn with it is drawn during a turn of its own.
unsafe impl Sync for Composer {}

/// What a layer shows.
pub enum Fill<'a> {
    /// A part of a picture, from 0 to 1.
    Picture(&'a Picture, Rect),
    Color([u8; 3]),
}

impl Composer {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let device = gpu.device();
        let code = compile(SHADERS, "quad", Stage::Vertex)?;
        let mut quad = None;
        unsafe { device.CreateVertexShader(bytes(&code), None, Some(&mut quad))? };
        let pixel_of = |text, name| {
            let code = compile(text, name, Stage::Pixel)?;
            let mut shader = None;
            unsafe { device.CreatePixelShader(bytes(&code), None, Some(&mut shader))? };
            shader.ok_or_else(Error::empty)
        };
        let pixel = |name| pixel_of(SHADERS, name);
        let sampler = |edge| {
            let desc = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, AddressU: edge, AddressV: edge, AddressW: edge, ..Default::default() };
            let mut sampler = None;
            unsafe { device.CreateSamplerState(&desc, Some(&mut sampler))? };
            sampler.ok_or_else(Error::empty)
        };
        let desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ..Default::default() };
        let mut raster = None;
        unsafe { device.CreateRasterizerState(&desc, Some(&mut raster))? };
        Ok(Self {
            quad: quad.ok_or_else(Error::empty)?,
            layer: pixel("layer")?,
            brightness: pixel("brightness")?,
            colours: pixel("colours")?,
            join: pixel("join")?,
            smooth: sampler(D3D11_TEXTURE_ADDRESS_CLAMP)?,
            around: sampler(D3D11_TEXTURE_ADDRESS_WRAP)?,
            blend: over(gpu)?,
            raster: raster.ok_or_else(Error::empty)?,
            draw: Constants::new(gpu, 0)?,
            change: pixel_of(FILTERS, "change")?,
            cross: pixel_of(FILTERS, "cross_over")?,
            set: Constants::new(gpu, 1)?,
            gpu: gpu.clone(),
        })
    }

    /// Draws `layers`, the lowest first, on `canvas`, which shows a scene of the size `scene`. Each has its
    /// corners there, top left first and on around it, and how much of it is seen.
    pub fn paint<'a>(&self, canvas: &Canvas, scene: Size, layers: impl Iterator<Item = (Fill<'a>, impl Into<[Point; 4]>, f32)>) -> Result<()> {
        let _turn = self.gpu.turn();
        let context = self.gpu.context();
        self.aim(&canvas.target, canvas.picture.size, true);
        unsafe {
            context.ClearRenderTargetView(&canvas.target, &[0.0, 0.0, 0.0, f32::from(u8::from(canvas.picture.opaque))]);
            context.PSSetShader(&self.layer, None);
        }
        for (fill, place, opacity) in layers {
            let corners = place.into().map(|(x, y)| [x / scene.0 as f32 * 2.0 - 1.0, 1.0 - y / scene.1 as f32 * 2.0]);
            let (part, mut draw) = match &fill {
                Fill::Picture(picture, part) => {
                    unsafe { context.PSSetShaderResources(0, Some(&[Some(picture.view.clone())])) };
                    let size = [picture.size.0 as f32, picture.size.1 as f32];
                    (*part, Draw { corners: [[0.0; 4]; 4], color: [0.0, 0.0, 0.0, opacity], size, flags: [1.0, f32::from(u8::from(picture.opaque))] })
                }
                Fill::Color(rgb) => {
                    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
                    (Rect::default(), Draw { corners: [[0.0; 4]; 4], color: [r, g, b, opacity], size: [1.0; 2], flags: [0.0; 2] })
                }
            };
            let (left, top, right, bottom) = (part.x, part.y, part.x + part.w, part.y + part.h);
            let uv = [[left, top], [right, top], [left, bottom], [right, bottom]];
            // Around the picture in the one, line by line in the other.
            for (n, corner) in [0, 1, 3, 2].into_iter().enumerate() {
                draw.corners[n] = [corners[corner][0], corners[corner][1], uv[n][0], uv[n][1]];
            }
            self.draw.set(context, &draw)?;
            unsafe { context.Draw(4, 0) };
        }
        self.done();
        Ok(())
    }

    /// Draws all of `from` on all of `to`, whatever their sizes.
    pub fn scale(&self, from: &Picture, to: &Canvas) -> Result<()> {
        let whole = Turned { rect: Rect::new(0.0, 0.0, 1.0, 1.0), degrees: 0.0 };
        self.paint(to, (1, 1), std::iter::once((Fill::Picture(from, whole.rect), whole, 1.0)))
    }

    /// Puts `from` in the colours of an encoder's picture of the same size.
    pub fn convert(&self, from: &Picture, to: &Nv12) -> Result<()> {
        let _turn = self.gpu.turn();
        let context = self.gpu.context();
        let corner = |x: f32, y: f32| [x * 2.0 - 1.0, 1.0 - y * 2.0, x, y];
        let size = [from.size.0 as f32, from.size.1 as f32];
        let corners = [corner(0.0, 0.0), corner(1.0, 0.0), corner(0.0, 1.0), corner(1.0, 1.0)];
        for (target, shader, scale) in [(&to.brightness, &self.brightness, 1), (&to.colours, &self.colours, 2)] {
            self.aim(target, (from.size.0 / scale, from.size.1 / scale), false);
            self.draw.set(context, &Draw { corners, color: [1.0; 4], size, flags: [1.0; 2] })?;
            unsafe {
                context.PSSetShader(shader, None);
                context.PSSetShaderResources(0, Some(&[Some(from.view.clone())]));
                context.Draw(4, 0);
            }
        }
        self.done();
        Ok(())
    }

    /// Draws a decoded picture: its brightness, its colours, and how opaque it is, if that is not all of it.
    pub(crate) fn join(&self, brightness: &ID3D11ShaderResourceView, colours: &ID3D11ShaderResourceView, solid: Option<&ID3D11ShaderResourceView>, to: &Canvas) -> Result<()> {
        let _turn = self.gpu.turn();
        let context = self.gpu.context();
        let corners = [[-1.0, 1.0, 0.0, 0.0], [1.0, 1.0, 1.0, 0.0], [-1.0, -1.0, 0.0, 1.0], [1.0, -1.0, 1.0, 1.0]];
        let size = to.picture.size;
        self.aim(&to.target, size, false);
        self.draw.set(context, &Draw { corners, color: [1.0; 4], size: [size.0 as f32, size.1 as f32], flags: [1.0, f32::from(u8::from(solid.is_none()))] })?;
        unsafe {
            context.PSSetShader(&self.join, None);
            context.PSSetShaderResources(0, Some(&[Some(brightness.clone()), Some(colours.clone()), solid.cloned()]));
            context.Draw(4, 0);
        }
        self.done();
        Ok(())
    }

    /// Draws all of `from` on all of `to`, instead of what was there, and does this to it with `extra`.
    pub(crate) fn work(&self, work: Work, set: &Set, from: &Picture, extra: Option<&Extra>, to: &Canvas) -> Result<()> {
        let _turn = self.gpu.turn();
        let context = self.gpu.context();
        self.set.set(context, set)?;
        unsafe {
            match extra {
                Some(Extra::Picture(p)) => context.PSSetShaderResources(1, Some(&[Some(p.view.clone())])),
                Some(Extra::Table(t)) => context.PSSetShaderResources(2, Some(&[Some(t.view.clone())])),
                None => {}
            }
            context.PSSetSamplers(1, Some(&[Some(self.around.clone())]));
        }
        let corners = [[-1.0, 1.0, 0.0, 0.0], [1.0, 1.0, 1.0, 0.0], [-1.0, -1.0, 0.0, 1.0], [1.0, -1.0, 1.0, 1.0]];
        self.aim(&to.target, to.picture.size, false);
        self.draw.set(context, &Draw { corners, color: [1.0; 4], size: [from.size.0 as f32, from.size.1 as f32], flags: [1.0, f32::from(u8::from(from.opaque))] })?;
        unsafe {
            context.PSSetShader(if let Work::Change = work { &self.change } else { &self.cross }, None);
            context.PSSetShaderResources(0, Some(&[Some(from.view.clone())]));
            context.Draw(4, 0);
        }
        self.done();
        Ok(())
    }

    fn aim(&self, target: &ID3D11RenderTargetView, size: Size, blend: bool) {
        let context = self.gpu.context();
        let port = D3D11_VIEWPORT { Width: size.0 as f32, Height: size.1 as f32, MaxDepth: 1.0, ..Default::default() };
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.OMSetBlendState(if blend { Some(&self.blend) } else { None }, None, u32::MAX);
            context.RSSetViewports(Some(&[port]));
            context.RSSetState(&self.raster);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.quad, None);
            context.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
        }
    }

    /// Lets go of what was drawn on and of what was drawn: the next may want them the other way round.
    fn done(&self) {
        unsafe {
            self.gpu.context().OMSetRenderTargets(None, None);
            self.gpu.context().PSSetShaderResources(0, Some(&[None, None, None]));
        }
    }
}

/// A picture as encoders take it: the brightness of each pixel, and a colour for two by two.
pub struct Nv12 {
    pub(crate) texture: ID3D11Texture2D,
    brightness: ID3D11RenderTargetView,
    colours: ID3D11RenderTargetView,
}

unsafe impl Send for Nv12 {}
unsafe impl Sync for Nv12 {}

impl Nv12 {
    /// Writes it out, its rows without gaps: first the brightness, then the colours.
    pub(crate) fn read(&self, gpu: &Gpu, into: &mut [u8]) -> Result<()> {
        gpu.read_texture(&self.texture, |data, pitch, desc| {
            let wide = desc.Width as usize;
            data.chunks(pitch).zip(into.chunks_exact_mut(wide)).for_each(|(from, to)| to.copy_from_slice(&from[..wide]));
        })
    }

    pub fn new(gpu: &Gpu, size: Size) -> Result<Self> {
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        // Some drivers' encoders only take textures that say so.
        let texture = gpu.texture(size, DXGI_FORMAT_NV12, bind | D3D11_BIND_VIDEO_ENCODER, None).or_else(|_| gpu.texture(size, DXGI_FORMAT_NV12, bind, None))?;
        Ok(Self { brightness: gpu.target(&texture, DXGI_FORMAT_R8_UNORM)?, colours: gpu.target(&texture, DXGI_FORMAT_R8G8_UNORM)?, texture })
    }
}

#[cfg(test)]
#[path = "tests/compose.rs"]
mod tests;
