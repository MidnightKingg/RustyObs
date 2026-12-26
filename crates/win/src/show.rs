//! Draws Umbercast's own window: triangles with pictures on them, as its interface library makes them.

use rusty_core::project::Size;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{Error, Interface, Result, s};

use crate::gpu::{Canvas, Constants, Gpu, Picture, Stage, bytes, compile, over};

/// The colours of a corner are darkened by how much shows through, and mixed as they are: that is how
/// the interface library counts.
const SHADERS: &str = "
cbuffer Window : register(b0) { float2 size; float2 opaque; };
Texture2D picture : register(t0);
SamplerState smooth : register(s0);
struct Corner { float4 at : SV_Position; float2 uv : UV; float4 color : COLOR; };
Corner corner(float2 at : POSITION, float2 uv : UV, float4 color : COLOR)
{
    Corner c;
    c.at = float4(at.x / size.x * 2 - 1, 1 - at.y / size.y * 2, 0, 1);
    c.uv = uv;
    c.color = color;
    return c;
}
float4 pixel(Corner c) : SV_Target
{
    if (opaque.x == 0) return picture.Sample(smooth, c.uv) * c.color;
    // The canvas and the scenes are shown smaller than they are: four places for each point, so that
    // fine lines do not flicker.
    float2 x = ddx(c.uv) / 4, y = ddy(c.uv) / 4;
    float3 sum = picture.Sample(smooth, c.uv + x + y).rgb + picture.Sample(smooth, c.uv + x - y).rgb
               + picture.Sample(smooth, c.uv - x + y).rgb + picture.Sample(smooth, c.uv - x - y).rgb;
    return float4(sum / 4, 1) * c.color;
}";

/// How long a corner is in memory: two places of two numbers each, and four bytes of colour.
const CORNER: usize = 20;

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
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    smooth: ID3D11SamplerState,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    window: Constants<[f32; 4]>,
    corners: Growing,
    indices: Growing,
}

/// What a window shows.
pub struct Surface {
    gpu: Gpu,
    chain: IDXGISwapChain2,
    /// Set when the next picture may be drawn without waiting for the display.
    ready: HANDLE,
    target: Option<ID3D11RenderTargetView>,
    size: Size,
}

/// A buffer that is made anew when more goes in than fits.
struct Growing {
    bind: D3D11_BIND_FLAG,
    buffer: Option<ID3D11Buffer>,
    room: usize,
}

impl Growing {
    fn new(bind: D3D11_BIND_FLAG) -> Self {
        Self { bind, buffer: None, room: 0 }
    }

    fn fill(&mut self, gpu: &Gpu, long: usize, mut parts: impl FnMut(&mut dyn FnMut(&[u8]))) -> Result<ID3D11Buffer> {
        if self.buffer.is_none() || self.room < long {
            self.room = long.next_power_of_two().max(1 << 16);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: self.room as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: self.bind.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            self.buffer = None;
            unsafe { gpu.device().CreateBuffer(&desc, None, Some(&mut self.buffer))? };
        }
        let buffer = self.buffer.clone().ok_or_else(Error::empty)?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            gpu.context().Map(&buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            let room = std::slice::from_raw_parts_mut(mapped.pData.cast::<u8>(), self.room);
            let mut at = 0;
            parts(&mut |part| {
                room[at..at + part.len()].copy_from_slice(part);
                at += part.len();
            });
            gpu.context().Unmap(&buffer, 0);
        }
        Ok(buffer)
    }
}

impl Brush {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let device = gpu.device();
        let vertex_code = compile(SHADERS, "corner", Stage::Vertex)?;
        let pixel_code = compile(SHADERS, "pixel", Stage::Pixel)?;
        let element = |name, format, at| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            Format: format,
            AlignedByteOffset: at,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            ..Default::default()
        };
        let elements = [
            element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0),
            element(s!("UV"), DXGI_FORMAT_R32G32_FLOAT, 8),
            element(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, 16),
        ];
        let clamp = D3D11_TEXTURE_ADDRESS_CLAMP;
        let sampler = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, AddressU: clamp, AddressV: clamp, AddressW: clamp, ..Default::default() };
        let raster = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), ..Default::default() };
        let (mut vertex, mut pixel, mut layout, mut smooth, mut state) = (None, None, None, None, None);
        unsafe {
            device.CreateVertexShader(bytes(&vertex_code), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytes(&pixel_code), None, Some(&mut pixel))?;
            device.CreateInputLayout(&elements, bytes(&vertex_code), Some(&mut layout))?;
            device.CreateSamplerState(&sampler, Some(&mut smooth))?;
            device.CreateRasterizerState(&raster, Some(&mut state))?;
        }
        Ok(Self {
            vertex: vertex.ok_or_else(Error::empty)?,
            pixel: pixel.ok_or_else(Error::empty)?,
            layout: layout.ok_or_else(Error::empty)?,
            smooth: smooth.ok_or_else(Error::empty)?,
            blend: over(gpu)?,
            raster: state.ok_or_else(Error::empty)?,
            window: Constants::new(gpu, 0)?,
            corners: Growing::new(D3D11_BIND_VERTEX_BUFFER),
            indices: Growing::new(D3D11_BIND_INDEX_BUFFER),
            gpu: gpu.clone(),
        })
    }

    /// `scale`: how many pixels one unit of the corners' places is.
    pub fn paint(&mut self, canvas: &Canvas, background: [f32; 4], scale: f32, pieces: &[Piece<'_>]) -> Result<()> {
        self.paint_on(&canvas.target, canvas.picture.size, background, scale, pieces)
    }

    fn paint_on(&mut self, target: &ID3D11RenderTargetView, size: Size, background: [f32; 4], scale: f32, pieces: &[Piece<'_>]) -> Result<()> {
        let gpu = self.gpu.clone();
        let _turn = gpu.turn();
        let context = gpu.context();
        let corners = self.corners.fill(&gpu, pieces.iter().map(|p| p.corners.len()).sum(), |put| pieces.iter().for_each(|p| put(p.corners)))?;
        let indices = self.indices.fill(&gpu, pieces.iter().map(|p| p.indices.len() * 4).sum(), |put| {
            for piece in pieces {
                // Numbers as bytes.
                put(unsafe { std::slice::from_raw_parts(piece.indices.as_ptr().cast(), piece.indices.len() * 4) });
            }
        })?;
        let port = D3D11_VIEWPORT { Width: size.0 as f32, Height: size.1 as f32, MaxDepth: 1.0, ..Default::default() };
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.ClearRenderTargetView(target, &background);
            context.OMSetBlendState(&self.blend, None, u32::MAX);
            context.RSSetViewports(Some(&[port]));
            context.RSSetState(&self.raster);
            context.IASetInputLayout(&self.layout);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetVertexBuffers(0, 1, Some(&Some(corners)), Some(&(CORNER as u32)), Some(&0));
            context.IASetIndexBuffer(&indices, DXGI_FORMAT_R32_UINT, 0);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
        }
        let (mut first_index, mut first_corner) = (0, 0);
        let mut opaque = None;
        for piece in pieces {
            let count = piece.indices.len() as u32;
            let [left, top, right, bottom] = piece.clip.map(|c| c as i32);
            if right > left && bottom > top {
                if opaque != Some(piece.picture.opaque) {
                    opaque = Some(piece.picture.opaque);
                    let window = [size.0 as f32 / scale, size.1 as f32 / scale, f32::from(u8::from(piece.picture.opaque)), 0.0];
                    self.window.set(context, &window)?;
                }
                unsafe {
                    context.RSSetScissorRects(Some(&[RECT { left, top, right, bottom }]));
                    context.PSSetShaderResources(0, Some(&[Some(piece.picture.view.clone())]));
                    context.DrawIndexed(count, first_index, first_corner);
                }
            }
            first_index += count;
            first_corner += (piece.corners.len() / CORNER) as i32;
        }
        unsafe {
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
            // The compositor sets no scissors, and does not expect any.
            context.RSSetState(None);
        }
        Ok(())
    }
}

impl Surface {
    pub fn new(gpu: &Gpu, window: isize, size: Size) -> Result<Self> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0.max(1),
            Height: size.1.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            ..Default::default()
        };
        unsafe {
            let factory: IDXGIFactory2 = gpu.device().cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let window = HWND(window as _);
            let chain: IDXGISwapChain2 = factory.CreateSwapChainForHwnd(gpu.device(), window, &desc, None, None)?.cast()?;
            factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
            chain.SetMaximumFrameLatency(1)?;
            Ok(Self { ready: chain.GetFrameLatencyWaitableObject(), chain, target: None, size: (desc.Width, desc.Height), gpu: gpu.clone() })
        }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn resize(&mut self, size: Size) -> Result<()> {
        if size == self.size || size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        let _turn = self.gpu.turn();
        self.target = None;
        unsafe {
            self.gpu.context().OMSetRenderTargets(None, None);
            self.chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT)?;
        }
        self.size = size;
        Ok(())
    }

    /// Paints everything, and shows it when the display is ready.
    pub fn draw(&mut self, brush: &mut Brush, background: [f32; 4], scale: f32, pieces: &[Piece<'_>]) -> Result<()> {
        // Here, not while showing it: then the device would be held, and the stage would wait too.
        unsafe { WaitForSingleObject(self.ready, 100) };
        let _turn = self.gpu.turn();
        let target = match &self.target {
            Some(target) => target.clone(),
            None => {
                let target = self.gpu.target(&unsafe { self.chain.GetBuffer(0)? }, DXGI_FORMAT_B8G8R8A8_UNORM)?;
                self.target.insert(target).clone()
            }
        };
        brush.paint_on(&target, self.size, background, scale, pieces)?;
        unsafe { self.chain.Present(1, DXGI_PRESENT(0)).ok() }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        _ = unsafe { CloseHandle(self.ready) };
    }
}

impl Picture {
    /// From pixels as the interface library has them: red first.
    pub fn from_rgba(gpu: &Gpu, size: Size, pixels: &[u8]) -> Result<Self> {
        let texture = gpu.texture(size, DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some((pixels, size.0 * 4)))?;
        Self::of(gpu, &texture, size, false)
    }

    /// Puts other pixels in a part of it, which begins at `at`.
    pub fn patch(&self, gpu: &Gpu, at: (u32, u32), size: Size, pixels: &[u8]) {
        let fits = at.0 + size.0 <= self.size.0 && at.1 + size.1 <= self.size.1 && pixels.len() >= (size.0 * size.1 * 4) as usize;
        if fits && size.0 > 0 && size.1 > 0 {
            let part = D3D11_BOX { left: at.0, top: at.1, front: 0, right: at.0 + size.0, bottom: at.1 + size.1, back: 1 };
            unsafe { gpu.context().UpdateSubresource(&self.texture, 0, Some(&part), pixels.as_ptr().cast(), size.0 * 4, 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangles_show_their_part_of_the_picture_inside_the_clip() {
        let gpu = Gpu::new().unwrap();
        // Red on the left, half a blue on the right.
        let picture = Picture::from_rgba(&gpu, (2, 1), &[0, 0, 0, 0, 0, 0, 128, 128]).unwrap();
        picture.patch(&gpu, (0, 0), (1, 1), &[255, 0, 0, 255]);
        picture.patch(&gpu, (2, 0), (1, 1), &[9; 4]);
        let corner = |x: f32, y: f32, u: f32| [x.to_le_bytes(), y.to_le_bytes(), u.to_le_bytes(), 0.5f32.to_le_bytes(), [255; 4]].concat();
        let corners = [corner(0.0, 0.0, 0.25), corner(10.0, 0.0, 0.25), corner(0.0, 20.0, 0.75), corner(10.0, 20.0, 0.75)].concat();
        let canvas = gpu.canvas((20, 40)).unwrap();
        let piece = Piece { corners: &corners, indices: &[0, 1, 2, 1, 2, 3], picture: &picture, clip: [0, 0, 10, 40] };
        // Twice, with a scale of 2: the second set of corners is found too.
        let small = Piece { corners: &corners, indices: &[0, 1, 2], picture: &picture, clip: [5, 5, 5, 9] };
        Brush::new(&gpu).unwrap().paint(&canvas, [0.0, 1.0, 0.0, 1.0], 2.0, &[small, piece]).unwrap();
        let pixels = gpu.read(&canvas).unwrap();
        let at = |x: usize, y: usize| <[u8; 3]>::try_from(&pixels[(y * 20 + x) * 4..][..3]).unwrap();
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 6);
        assert!(near(at(2, 0), [0, 0, 255]) && near(at(2, 39), [128, 127, 0]), "{:?} {:?}", at(2, 0), at(2, 39));
        assert_eq!(at(15, 1), [0, 255, 0], "outside the clip");
    }
}
