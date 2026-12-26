//! Sound devices, through WASAPI.

use std::mem::ManuallyDrop;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use umbercast_core::RATE;
use umbercast_core::mix::Frame;
use umbercast_core::project::Source;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{E_FAIL, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{BLOB, CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HSTRING, Interface, Owned, Ref, Result, implement};

use crate::clock::{self, SECOND};
use crate::sound::{Device, FILLED, Kind, Playing};
use crate::{com, desk, say};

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

const FORMAT: WAVEFORMATEX = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
/// Windows makes of it what the device wants.
const ANY: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

/// Whether another device has to be opened: `mine` was the one that Windows uses, and is not any more.
/// Looked at once a second.
fn changed(kind: Kind, wanted: &str, mine: &str, checked: &mut Instant) -> Result<bool> {
    if !wanted.is_empty() || checked.elapsed() < Duration::from_secs(1) {
        return Ok(false);
    }
    *checked = Instant::now();
    Ok(id(&find(kind, "")?)? != mine)
}

/// The programs whose sound can be heard: those with windows.
pub fn programs() -> Vec<desk::Window> {
    desk::windows()
}

/// Returns when it should stop, or when there is another to listen to.
pub(crate) fn listen(source: &Source, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>, using: &Mutex<Option<String>>) -> std::result::Result<(), String> {
    let said = |e: windows::core::Error| say(&e);
    let mut checked = Instant::now();
    match source {
        Source::Desktop { device } | Source::Microphone { device } => {
            let (kind, flags) = if let Source::Desktop { .. } = source { (Kind::Desktop, AUDCLNT_STREAMFLAGS_LOOPBACK) } else { (Kind::Microphone, 0) };
            let wanted = device.as_deref().unwrap_or_default();
            let device = find(kind, wanted).map_err(said)?;
            let mine = id(&device).map_err(said)?;
            let client = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(said)?;
            *using.lock().unwrap() = Some(mine.clone());
            hear_client(&client, flags, stop, hear, trouble, || changed(kind, wanted, &mine, &mut checked)).map_err(said)
        }
        Source::Program { program, title } => {
            if program.is_empty() {
                return Err("No program is chosen yet.".into());
            }
            com();
            let process = desk::find_window(&desk::windows(), program, title).and_then(desk::process_of).ok_or_else(|| format!("{program} is not running."))?;
            // Held, so that its number is not given to another.
            let running = unsafe { Owned::new(OpenProcess(PROCESS_SYNCHRONIZE, false, process).map_err(said)?) };
            let client = of_program(process).map_err(said)?;
            hear_client(&client, AUDCLNT_STREAMFLAGS_LOOPBACK, stop, hear, trouble, || {
                if checked.elapsed() < Duration::from_secs(1) {
                    return Ok(false);
                }
                checked = Instant::now();
                Ok(unsafe { WaitForSingleObject(*running, 0) } != WAIT_TIMEOUT)
            })
            .map_err(said)
        }
        _ => {
            thread::sleep(Duration::from_secs(1));
            Ok(())
        }
    }
}

/// Hands on what comes, until it should stop or `over` says that it is.
fn hear_client(client: &IAudioClient, flags: u32, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>, mut over: impl FnMut() -> Result<bool>) -> Result<()> {
    unsafe {
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, ANY | flags, SECOND / 5, 0, &FORMAT, None)?;
        let pieces: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        *trouble.lock().unwrap() = None;
        let mut silence = Vec::new();
        while !stop.load(Ordering::Relaxed) && !over()? {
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
        }
        client.Stop()
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(SyncSender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        _ = self.0.try_send(());
        Ok(())
    }
}

/// What a process and all that it began play. Windows has this since version 2004 of Windows 10.
fn of_program(process: u32) -> Result<IAudioClient> {
    let mut wanted = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 { ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: process, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE } },
    };
    // It would free what it points to, which is not its own.
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    let (tell, told) = sync_channel(1);
    let done: IActivateAudioInterfaceCompletionHandler = Done(tell).into();
    unsafe {
        let inside = &mut variant.Anonymous.Anonymous;
        inside.vt = VT_BLOB;
        inside.Anonymous.blob = BLOB { cbSize: size_of_val(&wanted) as u32, pBlobData: (&raw mut wanted).cast() };
        let work = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*variant), &done)?;
        if told.recv_timeout(Duration::from_secs(5)).is_err() {
            return Err(E_FAIL.into());
        }
        let (mut result, mut client) = (E_FAIL, None);
        work.GetActivateResult(&mut result, &mut client)?;
        result.ok()?;
        client.ok_or_else(windows::core::Error::empty)?.cast()
    }
}

/// Plays what is in the line of `now` until it should stop, or until there is another device to play on.
pub(crate) fn play(wanted: &str, stop: &AtomicBool, now: &Mutex<Playing>, trouble: &Mutex<Option<String>>) -> std::result::Result<(), String> {
    play_on(wanted, stop, now, trouble).map_err(|e| say(&e))
}

fn play_on(wanted: &str, stop: &AtomicBool, now: &Mutex<Playing>, trouble: &Mutex<Option<String>>) -> Result<()> {
    let device = find(Kind::Desktop, wanted)?;
    let mine = id(&device)?;
    let mut checked = Instant::now();
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, ANY, SECOND / 10, 0, &FORMAT, None)?;
        let room: IAudioRenderClient = client.GetService()?;
        let (most, mut given, mut started) = (FILLED.min(client.GetBufferSize()?), 0, false);
        while !stop.load(Ordering::Relaxed) && !changed(Kind::Desktop, wanted, &mine, &mut checked)? {
            let waiting = client.GetCurrentPadding()?;
            let count = most.saturating_sub(waiting);
            if count > 0 {
                let out = room.GetBuffer(count)?;
                let out = std::slice::from_raw_parts_mut(out.cast::<Frame>(), count as usize);
                {
                    let mut now = now.lock().unwrap();
                    now.played = (given - i64::from(waiting), clock::sample(clock::now()));
                    if now.device.is_none() {
                        now.device = Some(mine.clone());
                    }
                    now.line.take(given, out);
                }
                room.ReleaseBuffer(count, 0)?;
                given += i64::from(count);
            }
            if !std::mem::replace(&mut started, true) {
                client.Start()?;
                *trouble.lock().unwrap() = None;
            }
            thread::sleep(Duration::from_millis(5));
        }
        client.Stop()
    }
}
