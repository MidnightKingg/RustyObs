//! What plays on the computer, and what microphones hear.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rusty_core::RATE;
use rusty_core::mix::Frame;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{HSTRING, Result};

use crate::clock::{self, SECOND};
use crate::{com, say};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// What a speaker or headphone plays.
    Desktop,
    Microphone,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
}

fn all() -> Result<IMMDeviceEnumerator> {
    com();
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let text = device.GetId()?;
        let id = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(id)
    }
}

pub fn devices(kind: Kind) -> Vec<Device> {
    let list = || -> Result<Vec<Device>> {
        unsafe {
            let list = all()?.EnumAudioEndpoints(if kind == Kind::Desktop { eRender } else { eCapture }, DEVICE_STATE_ACTIVE)?;
            let one = |n| -> Result<Device> {
                let device = list.Item(n)?;
                let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                Ok(Device { id: id(&device)?, name })
            };
            Ok((0..list.GetCount()?).filter_map(|n| one(n).ok()).collect())
        }
    };
    list().unwrap_or_default()
}

fn find(kind: Kind, wanted: &str) -> Result<IMMDevice> {
    let all = all()?;
    unsafe {
        if wanted.is_empty() {
            all.GetDefaultAudioEndpoint(if kind == Kind::Desktop { eRender } else { eCapture }, eConsole)
        } else {
            all.GetDevice(&HSTRING::from(wanted))
        }
    }
}

/// Listens to a device until it is dropped. If it goes away, waits until it is back.
pub struct Listener {
    stop: Arc<AtomicBool>,
    trouble: Arc<Mutex<Option<String>>>,
}

impl Listener {
    /// `device`: its id, or nothing for the one that Windows uses. `hear` gets each piece, and the
    /// position its first sample was recorded at.
    pub fn start(kind: Kind, device: String, mut hear: impl FnMut(&[Frame], i64) + Send + 'static) -> Self {
        let this = Self { stop: Arc::default(), trouble: Arc::default() };
        let (stop, trouble) = (this.stop.clone(), this.trouble.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let ended = listen(kind, &device, &stop, &mut hear, &trouble);
                *trouble.lock().unwrap() = ended.err().map(|e| say(&e));
                if !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                }
            }
        });
        this
    }

    /// Why nothing is heard, if so.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Returns when it should stop, or when Windows uses another device now.
fn listen(kind: Kind, wanted: &str, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>) -> Result<()> {
    let device = find(kind, wanted)?;
    let mine = id(&device)?;
    let format = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | if kind == Kind::Desktop { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SECOND / 5, 0, &format, None)?;
        let pieces: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        *trouble.lock().unwrap() = None;
        let mut silence = Vec::new();
        let mut checked = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            while pieces.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0);
                pieces.GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut time))?;
                let unknown = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let at = if unknown { clock::sample(clock::now()) - i64::from(count) } else { clock::sample(clock::from_counter(time as i64)) };
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    silence.resize(count as usize, [0.0; 2]);
                    hear(&silence, at);
                } else {
                    // Two floats of four bytes each, as asked for.
                    hear(std::slice::from_raw_parts(data.cast::<Frame>(), count as usize), at);
                }
                pieces.ReleaseBuffer(count)?;
            }
            thread::sleep(Duration::from_millis(8));
            if wanted.is_empty() && checked.elapsed() > Duration::from_secs(1) {
                checked = Instant::now();
                if id(&find(kind, "")?)? != mine {
                    break;
                }
            }
        }
        client.Stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_is_not_there_says_so() {
        let listener = Listener::start(Kind::Microphone, "no such device".into(), |_, _| panic!("heard something"));
        let until = Instant::now() + Duration::from_secs(5);
        while listener.trouble().is_none() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Counts only: what is heard is thrown away at once.
    #[test]
    #[ignore = "listens to what this computer plays"]
    fn the_desktop_can_be_heard_and_a_missing_device_is_said() {
        let speakers = devices(Kind::Desktop);
        let first = Listener::start(Kind::Desktop, String::new(), |_, _| {});
        let named = Listener::start(Kind::Desktop, speakers[0].id.clone(), |_, _| {});
        let missing = Listener::start(Kind::Desktop, "no such device".into(), |_, _| {});
        std::thread::sleep(std::time::Duration::from_millis(700));
        assert_eq!((first.trouble(), named.trouble()), (None, None));
        assert!(missing.trouble().is_some());
    }
}
