//! The graphics device that everything shares, and the pictures on it.

use std::sync::Arc;

use umbercast_core::project::Size;
use windows::Win32::Foundation::{HMODULE, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ERROR_WAS_STILL_DRAWING, IDXGIAdapter, IDXGIDevice, IDXGIFactory1};
use windows::core::{BOOL, Error, Interface, PCSTR, Result};

struct Parts {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    turns: ID3D11Multithread,
}

/// The device. A clone is the same one.
#[derive(Clone)]
pub struct Gpu(Arc<Parts>);

// Direct3D 11 devices may be used from any thread, and the context is told to take turns.
unsafe impl Send for Gpu {}
unsafe impl Sync for Gpu {}

/// While it lives, no other thread draws in between.
pub struct Turn<'a>(&'a ID3D11Multithread);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        unsafe { self.0.Leave() }
    }
}

impl Gpu {
    /// The first graphics card, or the processor where there is none that can.
    pub fn new() -> Result<Self> {
        Self::on(None, D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Self::on(None, D3D_DRIVER_TYPE_WARP))
    }

    /// The first graphics card of this maker, by its number.
    pub fn made_by(vendor: u32) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut n = 0;
            // The search ends with an error when there are no more.
            loop {
                let card = factory.EnumAdapters1(n)?;
                if card.GetDesc1()?.VendorId == vendor {
                    return Self::on(Some(&card.cast()?), D3D_DRIVER_TYPE_UNKNOWN);
                }
                n += 1;
            }
        }
    }

    /// What the maker calls this one.
    pub fn name(&self) -> String {
        let card = self.0.device.cast::<IDXGIDevice>().and_then(|device| unsafe { device.GetAdapter()?.GetDesc() });
        card.map_or_else(|e| crate::say(&e), |card| crate::narrow(&card.Description))
    }

    /// How much memory of its own the largest card of this maker has: a card of its own has far more than
    /// one that is a part of the processor.
    pub fn memory(vendor: u32) -> usize {
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return 0 };
        let cards = (0..).map_while(|n| unsafe { factory.EnumAdapters1(n).ok()?.GetDesc1().ok() });
        cards.filter(|card| card.VendorId == vendor).map(|card| card.DedicatedVideoMemory).max().unwrap_or(0)
    }

    fn on(card: Option<&IDXGIAdapter>, kind: D3D_DRIVER_TYPE) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        if kind != D3D_DRIVER_TYPE_WARP {
            // The processor has no encoder to share pictures with, and refuses this.
            flags |= D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        }
        let levels = [D3D_FEATURE_LEVEL_11_0];
        unsafe { D3D11CreateDevice(card, kind, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))? };
        let (device, context) = (device.ok_or_else(Error::empty)?, context.ok_or_else(Error::empty)?);
        let turns: ID3D11Multithread = context.cast()?;
        _ = unsafe { turns.SetMultithreadProtected(true) };
        Ok(Self(Arc::new(Parts { device, context, turns })))
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.0.device
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.0.context
    }

    /// To be held while something is drawn: what is set for it must still be set when it is drawn.
    pub fn turn(&self) -> Turn<'_> {
        unsafe { self.0.turns.Enter() }
        Turn(&self.0.turns)
    }

    /// Why the device can be used no more, if so: its driver was updated, or it hung.
    pub fn lost(&self) -> Option<Error> {
        unsafe { self.0.device.GetDeviceRemovedReason() }.err()
    }

    pub(crate) fn texture(&self, size: Size, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG, pixels: Option<(&[u8], u32)>) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind.0 as u32,
            ..Default::default()
        };
        let first = match pixels {
            Some((data, pitch)) => {
                // The colours come after the brightness, in half as many rows.
                let rows = if format == DXGI_FORMAT_NV12 { size.1 * 3 / 2 } else { size.1 };
                if data.len() < (pitch * (rows - 1) + size.0) as usize {
                    return Err(Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG));
                }
                Some(D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), SysMemPitch: pitch, SysMemSlicePitch: 0 })
            }
            None => None,
        };
        let mut texture = None;
        unsafe { self.device().CreateTexture2D(&desc, first.as_ref().map(|f| f as *const _), Some(&mut texture))? };
        texture.ok_or_else(Error::empty)
    }

    /// The same, and what is below it shows through where nothing is drawn.
    pub fn sheet(&self, size: Size) -> Result<Canvas> {
        let mut canvas = self.canvas(size)?;
        canvas.picture.opaque = false;
        Ok(canvas)
    }

    /// Something that can be drawn on, and shown.
    pub fn canvas(&self, size: Size) -> Result<Canvas> {
        let texture = self.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, None)?;
        let target = self.target(&texture, DXGI_FORMAT_B8G8R8A8_UNORM)?;
        Ok(Canvas { picture: Picture::of(self, &texture, size, true)?, target })
    }

    pub(crate) fn target(&self, texture: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11RenderTargetView> {
        let desc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
        };
        let mut target = None;
        unsafe { self.device().CreateRenderTargetView(texture, Some(&desc), Some(&mut target))? };
        target.ok_or_else(Error::empty)
    }

    /// The pixels of a canvas, blue first, without gaps between the rows.
    pub fn read(&self, canvas: &Canvas) -> Result<Vec<u8>> {
        self.pixels(&canvas.picture)
    }

    /// The same of any picture.
    pub(crate) fn pixels(&self, picture: &Picture) -> Result<Vec<u8>> {
        self.read_texture(&picture.texture, |data, pitch, desc| {
            let wide = desc.Width as usize * 4;
            data.chunks(pitch).take(desc.Height as usize).flat_map(|row| &row[..wide]).copied().collect()
        })
    }

    /// Hands what is in a texture to `with`: the bytes, how many of them make a row, and what it is like.
    pub(crate) fn read_texture<T>(&self, texture: &ID3D11Texture2D, with: impl FnOnce(&[u8], usize, &D3D11_TEXTURE2D_DESC) -> T) -> Result<T> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let staged = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, ..desc };
        let mut copy = None;
        unsafe { self.device().CreateTexture2D(&staged, None, Some(&mut copy))? };
        let copy = copy.ok_or_else(Error::empty)?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context().CopyResource(&copy, texture);
            self.context().Flush();
            // Asked again and again instead of waiting in there: that would hold the device, and the stage would wait too.
            while let Err(e) = self.context().Map(&copy, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut mapped)) {
                if e.code() != DXGI_ERROR_WAS_STILL_DRAWING {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        // The colours of NV12 are below its brightness, half as high.
        let rows = if desc.Format == DXGI_FORMAT_NV12 { desc.Height * 3 / 2 } else { desc.Height };
        let data = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), (mapped.RowPitch * rows) as usize) };
        let out = with(data, mapped.RowPitch as usize, &desc);
        unsafe { self.context().Unmap(&copy, 0) };
        Ok(out)
    }
}

/// A picture that shaders can read.
#[derive(Clone)]
pub struct Picture {
    pub(crate) texture: ID3D11Texture2D,
    pub(crate) view: ID3D11ShaderResourceView,
    pub size: Size,
    /// Nothing shows through, whatever is in the fourth byte.
    pub opaque: bool,
    /// Shared by all that have this picture.
    pub(crate) used: Arc<()>,
}

unsafe impl Send for Picture {}
unsafe impl Sync for Picture {}

impl Picture {
    pub(crate) fn of(gpu: &Gpu, texture: &ID3D11Texture2D, size: Size, opaque: bool) -> Result<Self> {
        let mut view = None;
        unsafe { gpu.device().CreateShaderResourceView(texture, None, Some(&mut view))? };
        Ok(Self { texture: texture.clone(), view: view.ok_or_else(Error::empty)?, size, opaque, used: Arc::default() })
    }

    /// From pixels, blue first, with the colours already darkened by how much shows through.
    pub fn from_pixels(gpu: &Gpu, size: Size, pixels: &[u8], opaque: bool) -> Result<Self> {
        let texture = gpu.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, Some((pixels, size.0 * 4)))?;
        Self::of(gpu, &texture, size, opaque)
    }
}

/// A picture that can be drawn on.
#[derive(Clone)]
pub struct Canvas {
    pub picture: Picture,
    pub(crate) target: ID3D11RenderTargetView,
}

unsafe impl Send for Canvas {}
unsafe impl Sync for Canvas {}

/// A colour table on the graphics card.
#[derive(Clone)]
pub struct Table {
    pub(crate) view: ID3D11ShaderResourceView,
    pub(crate) edge: u32,
}

unsafe impl Send for Table {}
unsafe impl Sync for Table {}

impl Table {
    /// `colors`: four numbers for each, red first, and the red changes first from one to the next.
    pub fn new(gpu: &Gpu, edge: u32, colors: &[u16]) -> Result<Self> {
        let desc = D3D11_TEXTURE3D_DESC { Width: edge, Height: edge, Depth: edge, MipLevels: 1, Format: DXGI_FORMAT_R16G16B16A16_UNORM, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default() };
        let first = D3D11_SUBRESOURCE_DATA { pSysMem: colors.as_ptr().cast(), SysMemPitch: edge * 8, SysMemSlicePitch: edge * edge * 8 };
        let (mut texture, mut view) = (None, None);
        unsafe {
            gpu.device().CreateTexture3D(&desc, Some(&first), Some(&mut texture))?;
            gpu.device().CreateShaderResourceView(&texture.ok_or_else(Error::empty)?, None, Some(&mut view))?;
        }
        Ok(Self { view: view.ok_or_else(Error::empty)?, edge })
    }
}

pub enum Stage {
    Vertex,
    Pixel,
}

/// Compiles the function `name` of a shader's text. Its texts are Umbercast's own, so a mistake in one is
/// a mistake in the program, and says where.
pub fn compile(text: &str, name: &str, stage: Stage) -> Result<ID3DBlob> {
    let target = match stage {
        Stage::Vertex => c"vs_5_0",
        Stage::Pixel => c"ps_5_0",
    };
    let name = std::ffi::CString::new(name).map_err(|_| Error::from_hresult(RPC_E_CHANGED_MODE))?;
    let (mut code, mut errors) = (None, None);
    let made = unsafe {
        D3DCompile(
            text.as_ptr().cast(),
            text.len(),
            None,
            None,
            None,
            PCSTR(name.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let (Err(e), Some(errors)) = (&made, &errors) {
        return Err(Error::new(e.code(), String::from_utf8_lossy(bytes(errors)).trim()));
    }
    made?;
    code.ok_or_else(Error::empty)
}

pub fn bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

/// A buffer that shaders read `T` from, filled anew before each use. The second number is its register.
pub(crate) struct Constants<T>(ID3D11Buffer, u32, std::marker::PhantomData<T>);

impl<T: Copy> Constants<T> {
    pub fn new(gpu: &Gpu, register: u32) -> Result<Self> {
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<T>().next_multiple_of(16) as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let mut buffer = None;
        unsafe { gpu.device().CreateBuffer(&desc, None, Some(&mut buffer))? };
        Ok(Self(buffer.ok_or_else(Error::empty)?, register, std::marker::PhantomData))
    }

    pub fn set(&self, context: &ID3D11DeviceContext, value: &T) -> Result<()> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            context.Map(&self.0, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            mapped.pData.cast::<T>().write_unaligned(*value);
            context.Unmap(&self.0, 0);
            let buffers = [Some(self.0.clone())];
            context.VSSetConstantBuffers(self.1, Some(&buffers));
            context.PSSetConstantBuffers(self.1, Some(&buffers));
        }
        Ok(())
    }
}

/// How what is drawn covers what is there. Its colours are darkened by how much shows through already.
pub(crate) fn over(gpu: &Gpu) -> Result<ID3D11BlendState> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: BOOL(1),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut state = None;
    unsafe { gpu.device().CreateBlendState(&desc, Some(&mut state))? };
    state.ok_or_else(Error::empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_does_where_there_is_no_card() {
        let gpu = Gpu::on(None, D3D_DRIVER_TYPE_WARP).unwrap();
        let canvas = gpu.canvas((64, 36)).unwrap();
        crate::compose::Composer::new(&gpu).unwrap().paint(&canvas, (64, 36), std::iter::empty::<(crate::compose::Fill, umbercast_core::geometry::Turned, f32)>()).unwrap();
        assert_eq!(gpu.read(&canvas).unwrap().len(), 64 * 36 * 4);
    }

    /// Whoever reads a picture waits for the graphics card, which a game can keep busy. Nobody else may have to.
    #[test]
    fn others_draw_while_a_picture_is_read() {
        use crate::compose::{Composer, Fill};
        use std::time::{Duration, Instant};
        let gpu = Gpu::new().unwrap();
        let (composer, large) = (Composer::new(&gpu).unwrap(), gpu.canvas((2048, 2048)).unwrap());
        let stone = Picture::from_pixels(&gpu, (512, 512), &vec![90; 512 * 512 * 4], true).unwrap();
        let (all, whole) = (umbercast_core::geometry::Rect::new(0.0, 0.0, 1.0, 1.0), [(0.0, 0.0), (2048.0, 0.0), (0.0, 2048.0), (2048.0, 2048.0)]);
        // As many as keep this card busy for a while.
        let mut layers = 50;
        loop {
            composer.paint(&large, (2048, 2048), (0..layers).map(|_| (Fill::Picture(&stone, all), whole, 0.5))).unwrap();
            let (longest, reading) = std::thread::scope(|s| {
                let reads = s.spawn(|| {
                    let begun = Instant::now();
                    gpu.read(&large).unwrap();
                    begun.elapsed()
                });
                let mut longest = Duration::ZERO;
                while !reads.is_finished() {
                    let begun = Instant::now();
                    drop(gpu.turn());
                    longest = longest.max(begun.elapsed());
                    std::thread::sleep(Duration::from_millis(1));
                }
                (longest, reads.join().unwrap())
            });
            if reading > Duration::from_millis(80) {
                assert!(longest < reading / 3, "somebody else waited {longest:?}, while a picture was read for {reading:?}");
                return;
            }
            layers *= 2;
        }
    }
}
