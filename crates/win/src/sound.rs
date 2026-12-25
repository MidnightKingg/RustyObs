//! What plays on the computer, and what microphones hear.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rusty_core::RATE;
use rusty_core::mix::{Frame, Line};
use rusty_core::project::Source;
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
use crate::{com, desk, say};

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

/// Listens to a source until it is dropped. If that goes away, waits until it is back.
pub struct Listener {
    stop: Arc<AtomicBool>,
    trouble: Arc<Mutex<Option<String>>>,
    device: Arc<Mutex<Option<String>>>,
}

impl Listener {
    /// `source`: a device or a program; anything else is silent. `hear` gets each piece, and the position its
    /// first sample was recorded at.
    pub fn start(source: Source, mut hear: impl FnMut(&[Frame], i64) + Send + 'static) -> Self {
        let this = Self { stop: Arc::default(), trouble: Arc::default(), device: Arc::default() };
        let (stop, trouble, device) = (this.stop.clone(), this.trouble.clone(), this.device.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let ended = listen(&source, &stop, &mut hear, &trouble, &device);
                *trouble.lock().unwrap() = ended.err();
                *device.lock().unwrap() = None;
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

    /// The id of the device it listens to now.
    pub fn device(&self) -> Option<String> {
        self.device.lock().unwrap().clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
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

/// Returns when it should stop, or when there is another to listen to.
fn listen(source: &Source, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>, using: &Mutex<Option<String>>) -> std::result::Result<(), String> {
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

/// How much is with the device at once, and how much later than it comes a piece is played: that has to be
/// more, since pieces do not come on time to the millisecond.
const FILLED: u32 = RATE * 30 / 1000;
const LAG: i64 = RATE as i64 * 45 / 1000;

/// Plays what it is given on a device, until it is dropped.
pub struct Player {
    stop: Arc<AtomicBool>,
    trouble: Arc<Mutex<Option<String>>>,
    now: Arc<Mutex<Playing>>,
}

#[derive(Default)]
struct Playing {
    device: Option<String>,
    /// Counts what the device was given: its own clock runs a little fast or slow.
    line: Line,
    /// Which of these it played, and when.
    played: (i64, i64),
}

impl Player {
    /// `device`: its id, or nothing for the one that Windows uses.
    pub fn start(device: String) -> Self {
        let this = Self { stop: Arc::default(), trouble: Arc::default(), now: Arc::default() };
        let (stop, trouble, now) = (this.stop.clone(), this.trouble.clone(), this.now.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let ended = play(&device, &stop, &now, &trouble);
                *trouble.lock().unwrap() = ended.err().map(|e| say(&e));
                *now.lock().unwrap() = Playing::default();
                if !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                }
            }
        });
        this
    }

    /// Plays `piece` as soon as it can. `at` is the position at which it was due to come here.
    pub fn play(&self, piece: &[Frame], at: i64) {
        let mut now = self.now.lock().unwrap();
        if now.device.is_some() {
            let there = now.played.0 + at - now.played.1 + LAG;
            now.line.feed(piece, there);
        }
    }

    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().clone()
    }

    /// The id of the device it plays on now.
    pub fn device(&self) -> Option<String> {
        self.now.lock().unwrap().device.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn play(wanted: &str, stop: &AtomicBool, now: &Mutex<Playing>, trouble: &Mutex<Option<String>>) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn until(what: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn what_is_not_there_says_so() {
        let device = Listener::start(Source::Microphone { device: Some("no such device".into()) }, |_, _| panic!("heard something"));
        let program = Listener::start(Source::Program { program: "no such program.exe".into(), title: String::new() }, |_, _| panic!("heard something"));
        let player = Player::start("no such device".into());
        until(|| device.trouble().is_some() && player.trouble().is_some() && program.trouble().is_some());
        assert_eq!((program.trouble().unwrap().as_str(), player.device()), ("no such program.exe is not running.", None));
    }

    /// Counts only: what is heard is thrown away at once.
    #[test]
    #[ignore = "listens to what this computer plays"]
    fn the_desktop_and_a_program_can_be_heard() {
        let speakers = devices(Kind::Desktop);
        let first = Listener::start(Source::Desktop { device: None }, |_, _| {});
        let named = Listener::start(Source::Desktop { device: Some(speakers[0].id.clone()) }, |_, _| {});
        let window = desk::windows().into_iter().next().expect("a window that is open");
        let program = Listener::start(Source::Program { program: window.program, title: window.title }, |_, _| {});
        thread::sleep(Duration::from_millis(1500));
        assert_eq!((first.trouble(), named.trouble(), program.trouble()), (None, None, None));
        assert_eq!(named.device(), Some(speakers[0].id.clone()));
    }

    #[test]
    #[ignore = "opens the speakers, though it plays only silence"]
    fn a_player_takes_as_much_as_it_is_given() {
        let player = Player::start(String::new());
        until(|| player.device().is_some());
        let start = clock::sample(clock::now());
        let (first, _) = player.now.lock().unwrap().played;
        let mut short = 0;
        for n in 0..300 {
            let at = start + n * 480;
            while clock::sample(clock::now()) < at {
                thread::sleep(Duration::from_millis(1));
            }
            player.play(&[[0.0; 2]; 480], at);
            // What waits after the first moment: never nothing, and never much.
            let waits = player.now.lock().unwrap().line.waits();
            short += usize::from(n > 50 && !(1..4000).contains(&waits));
        }
        let (last, _) = player.now.lock().unwrap().played;
        assert!((last - first - 300 * 480).abs() < 4800, "{} samples in 3 s", last - first);
        assert!(short < 3 && player.trouble().is_none(), "{short} of 250 with nothing or too much");
    }
}
