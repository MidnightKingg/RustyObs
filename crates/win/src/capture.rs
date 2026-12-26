//! Displays and windows, captured by Windows itself (Windows.Graphics.Capture).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use umbercast_core::project::Size;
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
    /// How large it is now, if that is more than the pictures of the pool.
    outgrown: Mutex<Option<SizeInt32>>,
}

/// Captures until it is dropped.
pub struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    shared: Arc<Shared>,
    target: Target,
}

unsafe impl Send for Capture {}

impl Capture {
    /// Waits a moment for the first picture, so that nothing blinks where another capture was.
    pub fn start(gpu: &Gpu, target: Target, cursor: bool) -> Result<Self> {
        let mut size = None;
        loop {
            let this = Self::open(gpu, target, cursor, size)?;
            let until = Instant::now() + Duration::from_millis(100);
            // One that is minimized has none.
            while this.picture().is_none() && this.outgrown().is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(2));
            }
            // Windows does not always say at first how large it is.
            match this.outgrown() {
                Some(larger) if size.is_none() => size = Some(larger),
                _ => return Ok(this),
            }
        }
    }

    fn open(gpu: &Gpu, target: Target, cursor: bool, size: Option<SizeInt32>) -> Result<Self> {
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
        let size = size.map_or_else(|| item.Size(), Ok)?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, format, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        _ = session.SetIsCursorCaptureEnabled(cursor);
        // The yellow line around it; Windows 10 always draws it.
        _ = session.SetIsBorderRequired(false);
        let shared = Arc::new(Shared::default());
        let (gpu, hears) = (gpu.clone(), shared.clone());
        pool.FrameArrived(&TypedEventHandler::new(move |pool: Ref<Direct3D11CaptureFramePool>, _| {
            let frame = pool.ok()?.TryGetNextFrame()?;
            let now = frame.ContentSize()?;
            if now.Width > size.Width || now.Height > size.Height {
                // Larger than the pool's pictures: this one is cut off. The pool could be made anew here, but
                // that can lock up with a capture that is opened or closed at the same time, and what is not
                // drawn again stays cut off. So all of it is opened anew: `ended`.
                *hears.outgrown.lock().unwrap() = Some(now);
            } else {
                let texture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
                hears.keep(&gpu, &texture, (now.Width.max(1) as u32, now.Height.max(1) as u32))?;
            }
            frame.Close()
        }))?;
        session.StartCapture()?;
        Ok(Self { pool, session, shared, target })
    }

    /// The latest picture, once there is one.
    pub fn picture(&self) -> Option<Picture> {
        self.shared.latest.lock().unwrap().clone()
    }

    /// Why there is no picture, if so. Windows has one at once, and asks nobody: that is for other systems.
    pub fn trouble(&self) -> Option<String> {
        None
    }

    /// Whether the desktop asks the user what is captured.
    pub fn asks(&self) -> bool {
        false
    }

    /// Has it ask them again.
    pub fn ask_again(&mut self) {}

    fn outgrown(&self) -> Option<SizeInt32> {
        *self.shared.outgrown.lock().unwrap()
    }

    /// The window was closed, the display is gone, or it has become larger: it has to be opened anew.
    pub fn ended(&self) -> bool {
        // Asked, not told: Windows has an event for it, which does not come to a thread without messages.
        let there = match self.target {
            Target::Display(handle) => desk::display_is_there(handle),
            Target::Window(handle) => desk::window_is_there(handle),
        };
        !there || self.outgrown().is_some()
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

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
    };

    /// Of this thread. Windows never comes back from ending a capture if the same thread has just closed the window, so
    /// the capture goes first. Umbercast only captures windows of other programs, where that does not happen.
    fn window() -> HWND {
        unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, windows::core::w!("STATIC"), None, WS_POPUP | WS_VISIBLE, -30_000, -30_000, 64, 64, None, None, None, None).unwrap() }
    }

    fn resize(window: HWND, wide: i32, high: i32) {
        unsafe { SetWindowPos(window, None, 0, 0, wide, high, SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER).unwrap() };
    }

    #[test]
    #[ignore = "opens a window for a moment, beside all displays"]
    fn a_window_that_grows_is_captured_whole() {
        let (gpu, window) = (Gpu::new().unwrap(), window());
        let target = Target::Window(window.0 as isize);
        let small = Capture::start(&gpu, target, false).unwrap();
        assert_eq!(small.picture().unwrap().size, (64, 64));
        resize(window, 300, 200);
        let until = Instant::now() + Duration::from_secs(3);
        while !small.ended() {
            assert!(Instant::now() < until, "nobody says that it has grown");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(small.picture().unwrap().size, (64, 64), "a part is not taken for the whole");
        assert_eq!(Capture::start(&gpu, target, false).unwrap().picture().unwrap().size, (300, 200));
        // One is opened and closed all the time while the other changes its size: that must not lock up.
        let until = Instant::now() + Duration::from_secs(8);
        let mut kept = Capture::start(&gpu, target, false).unwrap();
        for n in 0.. {
            if Instant::now() > until {
                break;
            }
            resize(window, 100 + n * 37 % 500, 100 + n * 53 % 400);
            drop(Capture::start(&gpu, target, false).unwrap());
            if kept.ended() {
                kept = Capture::start(&gpu, target, false).unwrap();
            }
        }
        drop((kept, small));
        unsafe { DestroyWindow(window).unwrap() };
    }

    /// Games draw with the graphics card, and what they leave in the fourth byte means nothing.
    #[test]
    #[ignore = "opens a window for a moment, beside all displays"]
    fn nothing_shows_through_a_game() {
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2};
        let (gpu, window) = (Gpu::new().unwrap(), window());
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD, AlphaMode: DXGI_ALPHA_MODE_IGNORE, ..Default::default()
        };
        let chain = unsafe {
            let factory: IDXGIFactory2 = gpu.device().cast::<IDXGIDevice>().unwrap().GetAdapter().unwrap().GetParent().unwrap();
            let chain = factory.CreateSwapChainForHwnd(gpu.device(), window, &desc, None, None).unwrap();
            for _ in 0..3 {
                let (back, mut target) = (chain.GetBuffer::<ID3D11Texture2D>(0).unwrap(), None);
                gpu.device().CreateRenderTargetView(&back, None, Some(&mut target)).unwrap();
                gpu.context().ClearRenderTargetView(target.as_ref().unwrap(), &[0.8, 0.4, 0.2, 0.0]);
                chain.Present(1, DXGI_PRESENT(0)).ok().unwrap();
            }
            chain
        };
        let capture = Capture::start(&gpu, Target::Window(window.0 as isize), false).unwrap();
        let picture = capture.picture().unwrap();
        let pixel = gpu.read_texture(&picture.texture, |data, _, _| data[..4].to_vec()).unwrap();
        assert_eq!(pixel, [51, 102, 204, 255]);
        drop((capture, chain));
        unsafe { DestroyWindow(window).unwrap() };
    }

    /// Looks at the size only.
    #[test]
    #[ignore = "opens a window for a moment, beside all displays"]
    fn a_window_that_was_closed_has_ended() {
        let window = window();
        let capture = Capture::start(&Gpu::new().unwrap(), Target::Window(window.0 as isize), false).unwrap();
        assert!(!capture.ended());
        unsafe { DestroyWindow(window).unwrap() };
        assert!(capture.ended());
        std::thread::sleep(Duration::from_millis(50));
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
