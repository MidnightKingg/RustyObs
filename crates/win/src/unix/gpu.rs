//! The graphics device that everything shares, and the pictures on it, through Vulkan or, on a Mac, Metal.

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pollster::block_on;
use umbercast_core::project::Size;
use wgpu::util::{BufferInitDescriptor, DeviceExt};
use wgpu::*;

use crate::{Error, Result, wrong};

/// What pictures are made of: blue first, a byte for each colour.
pub(crate) const PIXELS: TextureFormat = TextureFormat::Bgra8Unorm;
/// Where in a buffer something for shaders may begin.
pub(crate) const STEP: usize = 256;
/// The graphics card did not answer for so long that it never will.
const PATIENCE: Duration = Duration::from_secs(10);

struct Parts {
    instance: Instance,
    adapter: Adapter,
    device: Device,
    queue: Queue,
    trouble: Arc<Mutex<Option<String>>>,
}

/// The device. A clone is the same one.
#[derive(Clone)]
pub struct Gpu(Arc<Parts>);

impl Gpu {
    /// The fastest graphics card, or the processor where there is none that can.
    pub fn new() -> Result<Self> {
        let instance = Instance::new(InstanceDescriptor { backends: Backends::VULKAN | Backends::METAL, ..InstanceDescriptor::new_without_display_handle() });
        let adapter = block_on(instance.request_adapter(&RequestAdapterOptions { power_preference: PowerPreference::HighPerformance, ..Default::default() })).map_err(|_| wrong("there is no driver for it"))?;
        let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).map_err(wrong)?;
        let trouble = Arc::<Mutex<Option<String>>>::default();
        let (lost, refused) = (trouble.clone(), trouble.clone());
        device.set_device_lost_callback(move |_, why| *lost.lock().unwrap() = Some(why));
        // If nobody listens, the program ends.
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| _ = refused.lock().unwrap().get_or_insert(e.to_string())));
        Ok(Self(Arc::new(Parts { instance, adapter, device, queue, trouble })))
    }

    pub(crate) fn device(&self) -> &Device {
        &self.0.device
    }

    pub(crate) fn queue(&self) -> &Queue {
        &self.0.queue
    }

    pub(crate) fn instance(&self) -> &Instance {
        &self.0.instance
    }

    pub(crate) fn adapter(&self) -> &Adapter {
        &self.0.adapter
    }

    /// What the maker calls this one.
    pub fn name(&self) -> String {
        self.0.adapter.get_info().name
    }

    /// Why the device can be used no more, if so: its driver was updated, or it hung.
    pub fn lost(&self) -> Option<Error> {
        self.0.trouble.lock().unwrap().as_ref().map(wrong)
    }

    pub(crate) fn texture(&self, size: Size, format: TextureFormat) -> Result<TextureView> {
        let most = self.device().limits().max_texture_dimension_2d;
        if size.0.min(size.1) == 0 || size.0.max(size.1) > most {
            return Err(wrong(format!("this graphics card makes no pictures of {}×{}", size.0, size.1)));
        }
        let texture = self.device().create_texture(&TextureDescriptor {
            label: None,
            size: Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Ok(texture.create_view(&TextureViewDescriptor::default()))
    }

    /// The same, and what is below it shows through where nothing is drawn.
    pub fn sheet(&self, size: Size) -> Result<Canvas> {
        Ok(Canvas { picture: Picture::of(self.texture(size, PIXELS)?, size, false) })
    }

    /// Something that can be drawn on, and shown.
    pub fn canvas(&self, size: Size) -> Result<Canvas> {
        Ok(Canvas { picture: Picture::of(self.texture(size, PIXELS)?, size, true) })
    }

    /// The pixels of a canvas, blue first, without gaps between the rows.
    pub fn read(&self, canvas: &Canvas) -> Result<Vec<u8>> {
        self.pixels(&canvas.picture)
    }

    /// The same of any picture.
    pub(crate) fn pixels(&self, picture: &Picture) -> Result<Vec<u8>> {
        let mut all = Vec::with_capacity(picture.size.0 as usize * picture.size.1 as usize * 4);
        self.rows(&[picture.view.texture()], picture.size.0 as usize * 4, |row| all.extend(row))?;
        Ok(all)
    }

    /// Hands on each row of these textures, one after another; all rows are `wide` bytes.
    pub(crate) fn rows(&self, from: &[&Texture], wide: usize, each: impl FnMut(&[u8])) -> Result<()> {
        let pitch = wide.next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let rows: u32 = from.iter().map(|t| t.height()).sum();
        let copy = self.device().create_buffer(&BufferDescriptor { label: None, size: (pitch * rows as usize) as u64, usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut orders = self.device().create_command_encoder(&CommandEncoderDescriptor::default());
        let mut above = 0;
        for texture in from {
            let layout = TexelCopyBufferLayout { offset: above * pitch as u64, bytes_per_row: Some(pitch as u32), rows_per_image: None };
            orders.copy_texture_to_buffer(texture.as_image_copy(), TexelCopyBufferInfo { buffer: &copy, layout }, texture.size());
            above += u64::from(texture.height());
        }
        let done = self.queue().submit([orders.finish()]);
        let (tell, told) = channel();
        copy.slice(..).map_async(MapMode::Read, move |ready| _ = tell.send(ready));
        self.device().poll(PollType::Wait { submission_index: done, timeout: Some(PATIENCE) }).map_err(wrong)?;
        // Another thread that waits may be the one who is told.
        told.recv_timeout(PATIENCE).map_err(wrong)?.map_err(wrong)?;
        if let Some(e) = self.lost() {
            return Err(e);
        }
        copy.slice(..).get_mapped_range().map_err(wrong)?.chunks(pitch).map(|row| &row[..wide]).for_each(each);
        Ok(())
    }

    /// Puts these bytes in all of a texture, a row every `pitch` of them.
    pub(crate) fn fill(&self, texture: &TextureView, bytes: &[u8], pitch: u32) {
        let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: None };
        self.queue().write_texture(texture.texture().as_image_copy(), bytes, layout, texture.texture().size());
    }

    /// A buffer with this in it, for shaders to read.
    pub(crate) fn buffer(&self, contents: &[u8], usage: BufferUsages) -> Buffer {
        self.device().create_buffer_init(&BufferInitDescriptor { label: None, contents, usage })
    }

    /// `values` in one buffer for shaders, `STEP` bytes from one to the next.
    pub(crate) fn constants<T: bytemuck::Pod>(&self, values: &[T]) -> Buffer {
        let mut all = vec![0; values.len().max(1) * STEP];
        all.as_chunks_mut::<STEP>().0.iter_mut().zip(values).for_each(|(to, from)| to[..size_of::<T>()].copy_from_slice(bytemuck::bytes_of(from)));
        self.buffer(&all, BufferUsages::UNIFORM)
    }

    /// Smooth between the pixels.
    pub(crate) fn sampler(&self, beyond_the_edge: AddressMode) -> Sampler {
        let (edge, smooth) = (beyond_the_edge, FilterMode::Linear);
        self.device().create_sampler(&SamplerDescriptor { address_mode_u: edge, address_mode_v: edge, address_mode_w: edge, mag_filter: smooth, min_filter: smooth, ..Default::default() })
    }
}

/// The value number `n` of `Gpu::constants`.
pub(crate) fn constant<T>(all: &Buffer, n: usize) -> BindingResource<'_> {
    BindingResource::Buffer(BufferBinding { buffer: all, offset: (n * STEP) as u64, size: BufferSize::new(size_of::<T>() as u64) })
}

/// What shaders are given, by its number: both kinds of them see all of it.
pub(crate) fn given(device: &Device, kinds: &[BindingType]) -> BindGroupLayout {
    let entries: Vec<_> = kinds.iter().zip(0..).map(|(ty, binding)| BindGroupLayoutEntry { binding, visibility: ShaderStages::VERTEX_FRAGMENT, ty: *ty, count: None }).collect();
    device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: &entries })
}

pub(crate) const NUMBERS: BindingType = BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
pub(crate) const SAMPLER: BindingType = BindingType::Sampler(SamplerBindingType::Filtering);

pub(crate) const fn colours(view_dimension: TextureViewDimension) -> BindingType {
    BindingType::Texture { sample_type: TextureSampleType::Float { filterable: true }, view_dimension, multisampled: false }
}

pub(crate) fn bind(device: &Device, layout: &BindGroupLayout, all: &[BindingResource<'_>]) -> BindGroup {
    let entries: Vec<_> = all.iter().zip(0..).map(|(resource, binding)| BindGroupEntry { binding, resource: resource.clone() }).collect();
    device.create_bind_group(&BindGroupDescriptor { label: None, layout, entries: &entries })
}

/// A picture that shaders can read.
#[derive(Clone)]
pub struct Picture {
    pub(crate) view: TextureView,
    pub size: Size,
    /// Nothing shows through, whatever is in the fourth byte.
    pub opaque: bool,
    /// Shared by all that have this picture.
    pub(crate) used: Arc<()>,
}

impl Picture {
    pub(crate) fn of(view: TextureView, size: Size, opaque: bool) -> Self {
        Self { view, size, opaque, used: Arc::default() }
    }

    /// From pixels, blue first, with the colours already darkened by how much shows through.
    pub fn from_pixels(gpu: &Gpu, size: Size, pixels: &[u8], opaque: bool) -> Result<Self> {
        Self::made(gpu, size, pixels, opaque, PIXELS)
    }

    /// From pixels as the interface library has them: red first.
    pub fn from_rgba(gpu: &Gpu, size: Size, pixels: &[u8]) -> Result<Self> {
        Self::made(gpu, size, pixels, false, TextureFormat::Rgba8Unorm)
    }

    fn made(gpu: &Gpu, size: Size, pixels: &[u8], opaque: bool, format: TextureFormat) -> Result<Self> {
        let this = Self::of(gpu.texture(size, format)?, size, opaque);
        if pixels.len() < size.0 as usize * size.1 as usize * 4 {
            return Err(wrong("a picture is not whole"));
        }
        this.patch(gpu, (0, 0), size, pixels);
        Ok(this)
    }

    /// Puts other pixels in a part of it, which begins at `at`.
    pub fn patch(&self, gpu: &Gpu, at: (u32, u32), size: Size, pixels: &[u8]) {
        let fits = at.0 + size.0 <= self.size.0 && at.1 + size.1 <= self.size.1 && pixels.len() >= size.0 as usize * size.1 as usize * 4;
        if fits && size.0 > 0 && size.1 > 0 {
            let to = TexelCopyTextureInfo { origin: Origin3d { x: at.0, y: at.1, z: 0 }, ..self.view.texture().as_image_copy() };
            let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.0 * 4), rows_per_image: None };
            gpu.queue().write_texture(to, pixels, layout, Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 });
        }
    }
}

/// A picture that can be drawn on.
#[derive(Clone)]
pub struct Canvas {
    pub picture: Picture,
}

/// A colour table on the graphics card.
#[derive(Clone)]
pub struct Table {
    pub(crate) view: TextureView,
    pub(crate) edge: u32,
}

impl Table {
    /// `colors`: four numbers for each, red first, and the red changes first from one to the next.
    pub fn new(gpu: &Gpu, edge: u32, colors: &[u16]) -> Result<Self> {
        if edge == 0 || edge > gpu.device().limits().max_texture_dimension_3d || colors.len() < edge.pow(3) as usize * 4 {
            return Err(wrong("the color table is too large"));
        }
        let texture = gpu.device().create_texture(&TextureDescriptor {
            label: None,
            size: Extent3d { width: edge, height: edge, depth_or_array_layers: edge },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            // Every graphics card is smooth between these; between whole numbers of 16 bits, not every one.
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let halves: Vec<u16> = colors.iter().map(|c| half(*c)).collect();
        let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(edge * 8), rows_per_image: Some(edge) };
        gpu.queue().write_texture(texture.as_image_copy(), bytemuck::cast_slice(&halves), layout, texture.size());
        Ok(Self { view: texture.create_view(&TextureViewDescriptor::default()), edge })
    }
}

/// A part of 65535 as a number of 16 bits with a point in it.
fn half(part: u16) -> u16 {
    // Below, such numbers are made in another way; it is less than a hundredth of a step of what is seen.
    if part < 4 { 0 } else { ((((f32::from(part) / 65_535.0).to_bits() + 0x1000) >> 13) - (112 << 10)) as u16 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_comes_back_as_it_was() {
        let gpu = Gpu::new().unwrap();
        // Not as wide as the rows of a copy have to be.
        let pixels: Vec<u8> = (0..77 * 5 * 4).map(|n| n as u8).collect();
        assert_eq!(gpu.pixels(&Picture::from_pixels(&gpu, (77, 5), &pixels, false).unwrap()).unwrap(), pixels);
        assert!(Picture::from_pixels(&gpu, (77, 6), &pixels, false).is_err());
        assert!(gpu.canvas((0, 5)).is_err() && gpu.canvas((1_000_000, 5)).is_err());
        assert_eq!(gpu.lost(), None);
    }

    #[test]
    fn numbers_get_a_point() {
        assert_eq!([0, 65_535, 32_768, 16_384, 4].map(half), [0, 0x3C00, 0x3800, 0x3400, 0x0400]);
    }
}
