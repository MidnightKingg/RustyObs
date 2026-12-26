//! Draws layers on a canvas, and canvases for the encoders.

use rusty_core::geometry::{Point, Rect, Turned};
use rusty_core::project::Size;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Error, Result};

use crate::filter::Filters;
use crate::gpu::{Canvas, Constants, Gpu, Picture, Stage, bytes, compile, over};

const SHADERS: &str = include_str!("compose.hlsl");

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
    pub(crate) filters: Filters,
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
        let pixel = |name| {
            let code = compile(SHADERS, name, Stage::Pixel)?;
            let mut shader = None;
            unsafe { device.CreatePixelShader(bytes(&code), None, Some(&mut shader))? };
            shader.ok_or_else(Error::empty)
        };
        let clamp = D3D11_TEXTURE_ADDRESS_CLAMP;
        let desc = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, AddressU: clamp, AddressV: clamp, AddressW: clamp, ..Default::default() };
        let mut smooth = None;
        unsafe { device.CreateSamplerState(&desc, Some(&mut smooth))? };
        let desc = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ..Default::default() };
        let mut raster = None;
        unsafe { device.CreateRasterizerState(&desc, Some(&mut raster))? };
        Ok(Self {
            quad: quad.ok_or_else(Error::empty)?,
            layer: pixel("layer")?,
            brightness: pixel("brightness")?,
            colours: pixel("colours")?,
            join: pixel("join")?,
            smooth: smooth.ok_or_else(Error::empty)?,
            blend: over(gpu)?,
            raster: raster.ok_or_else(Error::empty)?,
            draw: Constants::new(gpu, 0)?,
            filters: Filters::new(gpu)?,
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

    /// Draws all of `from` on all of `to` with `shader`, instead of what was there.
    pub(crate) fn cover(&self, shader: &ID3D11PixelShader, from: &Picture, to: &Canvas) -> Result<()> {
        let context = self.gpu.context();
        let corners = [[-1.0, 1.0, 0.0, 0.0], [1.0, 1.0, 1.0, 0.0], [-1.0, -1.0, 0.0, 1.0], [1.0, -1.0, 1.0, 1.0]];
        self.aim(&to.target, to.picture.size, false);
        self.draw.set(context, &Draw { corners, color: [1.0; 4], size: [from.size.0 as f32, from.size.1 as f32], flags: [1.0, f32::from(u8::from(from.opaque))] })?;
        unsafe {
            context.PSSetShader(shader, None);
            context.PSSetShaderResources(0, Some(&[Some(from.view.clone())]));
            context.Draw(4, 0);
        }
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
    pub(crate) fn done(&self) {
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
    pub fn new(gpu: &Gpu, size: Size) -> Result<Self> {
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        // Some drivers' encoders only take textures that say so.
        let texture = gpu.texture(size, DXGI_FORMAT_NV12, bind | D3D11_BIND_VIDEO_ENCODER, None).or_else(|_| gpu.texture(size, DXGI_FORMAT_NV12, bind, None))?;
        Ok(Self { brightness: gpu.target(&texture, DXGI_FORMAT_R8_UNORM)?, colours: gpu.target(&texture, DXGI_FORMAT_R8G8_UNORM)?, texture })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(pixels: &[u8], wide: usize, x: usize, y: usize) -> [u8; 3] {
        let at = (y * wide + x) * 4;
        [pixels[at + 2], pixels[at + 1], pixels[at]]
    }

    fn upright(x: f32, y: f32, w: f32, h: f32) -> Turned {
        Turned { rect: Rect::new(x, y, w, h), degrees: 0.0 }
    }

    #[test]
    fn layers_cover_each_other_in_order() {
        let gpu = Gpu::new().unwrap();
        let (composer, canvas) = (Composer::new(&gpu).unwrap(), gpu.canvas((200, 100)).unwrap());
        // Red on the left half of it, and half of it shows through.
        let half: Vec<u8> = (0..16).flat_map(|n| if n % 4 < 2 { [0, 0, 128, 128] } else { [128, 0, 0, 128] }).collect();
        let picture = Picture::from_pixels(&gpu, (4, 4), &half, false).unwrap();
        let layers = [
            (Fill::Color([0, 200, 0]), upright(0.0, 0.0, 200.0, 200.0), 1.0),
            (Fill::Picture(&picture, Rect::new(0.0, 0.0, 0.5, 1.0)), upright(200.0, 0.0, 200.0, 200.0), 1.0),
            (Fill::Color([255; 3]), Turned { rect: Rect::new(80.0, 20.0, 40.0, 160.0), degrees: 90.0 }, 0.5),
        ];
        // The scene is twice as large as the canvas.
        composer.paint(&canvas, (400, 200), layers.into_iter()).unwrap();
        let pixels = gpu.read(&canvas).unwrap();
        let at = |x, y| pixel(&pixels, 200, x, y);
        // Graphics cards round in their own ways.
        let is = |x, y, rgb: [u8; 3]| at(x, y).iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 1);
        assert!(is(5, 5, [0, 200, 0]) && is(150, 50, [128, 0, 0]), "cropped to its left half, half black");
        assert!(is(50, 20, [0, 200, 0]) && is(50, 50, [128, 228, 128]) && is(12, 50, [128, 228, 128]), "on its side");
    }

    #[test]
    fn a_fine_pattern_drawn_small_is_even() {
        let gpu = Gpu::new().unwrap();
        let (composer, canvas) = (Composer::new(&gpu).unwrap(), gpu.canvas((100, 100)).unwrap());
        let stripes: Vec<u8> = (0..800 * 800).flat_map(|n| if n % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
        composer.scale(&Picture::from_pixels(&gpu, (800, 800), &stripes, true).unwrap(), &canvas).unwrap();
        let pixels = gpu.read(&canvas).unwrap();
        assert!(pixels.chunks(4).all(|p| (120..=136).contains(&p[0])));
    }

    #[test]
    fn the_encoders_get_the_right_colours() {
        let gpu = Gpu::new().unwrap();
        let (composer, canvas) = (Composer::new(&gpu).unwrap(), gpu.canvas((64, 32)).unwrap());
        // From BT.709: white, black, and the three colours.
        for (rgb, expected) in [([255; 3], [235, 128, 128]), ([0; 3], [16, 128, 128]), ([255, 0, 0], [63, 102, 240]), ([0, 255, 0], [173, 42, 26]), ([0, 0, 255], [32, 240, 118])] {
            composer.paint(&canvas, (64, 32), std::iter::once((Fill::Color(rgb), upright(0.0, 0.0, 64.0, 32.0), 1.0))).unwrap();
            let to = Nv12::new(&gpu, (64, 32)).unwrap();
            composer.convert(&canvas.picture, &to).unwrap();
            let yuv = gpu.read_texture(&to.texture, |data, pitch, _| [data[pitch * 9 + 9], data[pitch * 40 + 8], data[pitch * 40 + 9]]).unwrap();
            for (got, wanted) in yuv.into_iter().zip(expected) {
                assert!(got.abs_diff(wanted) <= 1, "{rgb:?}: {yuv:?} is not {expected:?}");
            }
        }
    }
}
