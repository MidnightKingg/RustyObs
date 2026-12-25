//! Displays and windows, captured by Windows itself (Windows.Graphics.Capture).

use std::sync::{Arc, Mutex};

use rusty_core::project::Size;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Interface, Ref, Result};

use crate::{com, desk};
use crate::gpu::{Gpu, Picture};

/// The handle of what is captured.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Display(isize),
    Window(isize),
}

#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Picture>>,
}

/// Captures until it is dropped.
pub struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    shared: Arc<Shared>,
    target: Target,
}

unsafe impl Send for Capture {}

struct Free<T>(T);
unsafe impl<T> Send for Free<T> {}

impl Capture {
    pub fn start(gpu: &Gpu, target: Target, cursor: bool) -> Result<Self> {
        com();
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe {
            match target {
                Target::Display(handle) => interop.CreateForMonitor(HMONITOR(handle as _))?,
                Target::Window(handle) => interop.CreateForWindow(HWND(handle as _))?,
            }
        };
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&gpu.device().cast::<IDXGIDevice>()?)? }.cast()?;
        let format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
        let first = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, format, 2, first)?;
        let session = pool.CreateCaptureSession(&item)?;
        _ = session.SetIsCursorCaptureEnabled(cursor);
        // The yellow line around it; Windows 10 always draws it.
        _ = session.SetIsBorderRequired(false);
        let shared = Arc::new(Shared::default());
        let (gpu, device, hears, made) = (gpu.clone(), Free(device), shared.clone(), Mutex::new(first));
        pool.FrameArrived(&TypedEventHandler::new(move |pool: Ref<Direct3D11CaptureFramePool>, _| {
            let device = &device;
            let pool = pool.ok()?;
            // How large the pool's pictures are.
            let mut size = made.lock().unwrap();
            let frame = pool.TryGetNextFrame()?;
            let now = frame.ContentSize()?;
            let texture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
            // What is larger than the pool's pictures is cut off in this one, and right in the next.
            let seen = (now.Width.min(size.Width).max(1) as u32, now.Height.min(size.Height).max(1) as u32);
            hears.keep(&gpu, &texture, seen)?;
            frame.Close()?;
            if (now.Width, now.Height) != (size.Width, size.Height) && now.Width > 0 && now.Height > 0 {
                *size = SizeInt32 { Width: now.Width, Height: now.Height };
                pool.Recreate(&device.0, format, 2, *size)?;
            }
            Ok(())
        }))?;
        session.StartCapture()?;
        Ok(Self { pool, session, shared, target })
    }

    /// The latest picture, once there is one.
    pub fn picture(&self) -> Option<Picture> {
        self.shared.latest.lock().unwrap().clone()
    }

    /// The window was closed, or the display is gone.
    pub fn ended(&self) -> bool {
        // Asked, not told: Windows has an event for it, which does not come to a thread without messages.
        match self.target {
            Target::Display(handle) => !desk::display_is_there(handle),
            Target::Window(handle) => !desk::window_is_there(handle),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        _ = self.session.Close();
        _ = self.pool.Close();
    }
}

impl Shared {
    /// Copies a picture out of the pool, which uses it again. One copy is enough: the device does things
    /// in the order they are asked, so what was drawn with the last one is done.
    fn keep(&self, gpu: &Gpu, from: &ID3D11Texture2D, size: Size) -> Result<()> {
        let mut latest = self.latest.lock().unwrap();
        if latest.as_ref().is_none_or(|picture| picture.size != size) {
            let texture = gpu.texture(size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, None)?;
            *latest = Some(Picture::of(gpu, &texture, size, false)?);
        }
        if let Some(picture) = &*latest {
            let part = D3D11_BOX { left: 0, top: 0, front: 0, right: size.0, bottom: size.1, back: 1 };
            unsafe { gpu.context().CopySubresourceRegion(&picture.texture, 0, 0, 0, 0, from, 0, Some(&part)) };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks at the size only.
    #[test]
    #[ignore = "opens a window for a moment, beside all displays"]
    fn a_window_that_was_closed_has_ended() {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE};
        let window = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, windows::core::w!("STATIC"), None, WS_POPUP | WS_VISIBLE, -30_000, -30_000, 64, 64, None, None, None, None).unwrap() };
        let capture = Capture::start(&Gpu::new().unwrap(), Target::Window(window.0 as isize), false).unwrap();
        assert!(!capture.ended());
        unsafe { DestroyWindow(window).unwrap() };
        assert!(capture.ended());
    }

    #[test]
    #[ignore = "captures the displays of this computer"]
    fn every_display_can_be_captured() {
        let gpu = Gpu::new().unwrap();
        for display in desk::displays() {
            let capture = Capture::start(&gpu, Target::Display(display.handle), true).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while capture.picture().is_none() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // A test has no manifest, so Windows tells it smaller sizes on a scaled display.
            let shape = |size: Size| size.0 as f32 / size.1 as f32;
            assert!((shape(capture.picture().unwrap().size) - shape(display.size)).abs() < 0.01, "{}", display.label);
            assert!(!capture.ended());
        }
        assert!(Capture::start(&gpu, Target::Window(1), true).is_err(), "no such window");
    }
}
