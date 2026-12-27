//! Sound devices and programs that play. What the Mac or a program plays comes from ScreenCaptureKit, so that nobody has to
//! install a driver; microphones come through AVFoundation, and what Umbercast plays goes through an audio queue.

use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
use objc2_audio_toolbox::{AudioQueueAllocateBuffer, AudioQueueBufferRef, AudioQueueDispose, AudioQueueEnqueueBuffer, AudioQueueNewOutput, AudioQueueRef, AudioQueueSetProperty, AudioQueueStart, kAudioQueueProperty_CurrentDevice};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession, AVMediaTypeAudio,
};
use objc2_avf_audio::{AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey, AVLinearPCMIsNonInterleaved, AVSampleRateKey};
use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress, kAudioDevicePropertyDeviceUID, kAudioDevicePropertyStreams, kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain, kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};
use objc2_core_audio_types::{AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMClock, CMSampleBuffer, CMSyncConvertTime, CMTime};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use objc2_screen_capture_kit::{SCContentFilter, SCRunningApplication, SCStreamConfiguration, SCStreamOutputType};
use umbercast_core::RATE;
use umbercast_core::mix::Frame;
use umbercast_core::project::Source;

use super::kit::{self, Stream, said, tidy};
use super::{clock, desk};
use crate::sound::{Device, FILLED, Kind, Playing};

/// How long nothing may come before it is looked whether to go on, and how often whether there is another device.
const BEAT: Duration = Duration::from_millis(100);
const LOOK: Duration = Duration::from_millis(500);
const FRAME: usize = size_of::<Frame>();
/// How much is played at once.
const PIECE: u32 = RATE / 100;

/// What an object of the sound system says of itself. <https://developer.apple.com/documentation/coreaudio/core-audio-functions>
fn ask<T: Copy>(object: AudioObjectID, what: u32, scope: u32) -> Vec<T> {
    let mut place = AudioObjectPropertyAddress { mSelector: what, mScope: scope, mElement: kAudioObjectPropertyElementMain };
    let (place, mut bytes) = (NonNull::from(&mut place), 0u32);
    unsafe {
        if AudioObjectGetPropertyDataSize(object, place, 0, ptr::null(), NonNull::from(&mut bytes)) != 0 {
            return Vec::new();
        }
        let mut all = vec![MaybeUninit::<T>::uninit(); bytes as usize / size_of::<T>()];
        let Some(to) = NonNull::new(all.as_mut_ptr()).filter(|_| !all.is_empty()) else { return Vec::new() };
        if AudioObjectGetPropertyData(object, place, 0, ptr::null(), NonNull::from(&mut bytes), to.cast()) != 0 {
            return Vec::new();
        }
        // It may be less than was said before.
        all.truncate(bytes as usize / size_of::<T>());
        all.into_iter().map(|one| one.assume_init()).collect()
    }
}

fn text(object: AudioObjectID, what: u32) -> Option<String> {
    let text = ask::<*mut CFString>(object, what, kAudioObjectPropertyScopeGlobal).first().copied().and_then(NonNull::new)?;
    // Whoever asks for it has to let go of it.
    Some(unsafe { CFRetained::from_raw(text) }.to_string())
}

pub fn devices(kind: Kind) -> Vec<Device> {
    let side = if kind == Kind::Desktop { kAudioObjectPropertyScopeOutput } else { kAudioObjectPropertyScopeInput };
    let all = ask::<AudioObjectID>(kAudioObjectSystemObject as AudioObjectID, kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal);
    let there = all.into_iter().filter(|d| !ask::<AudioObjectID>(*d, kAudioDevicePropertyStreams, side).is_empty());
    there.filter_map(|d| text(d, kAudioDevicePropertyDeviceUID).map(|id| Device { name: text(d, kAudioObjectPropertyName).unwrap_or_else(|| id.clone()), id })).collect()
}

/// The device that is wanted or, for nothing, the one that macOS uses.
fn find(kind: Kind, wanted: &str) -> Result<String, String> {
    let usual = if kind == Kind::Desktop { kAudioHardwarePropertyDefaultOutputDevice } else { kAudioHardwarePropertyDefaultInputDevice };
    let usual = || ask::<AudioObjectID>(kAudioObjectSystemObject as AudioObjectID, usual, kAudioObjectPropertyScopeGlobal).first().and_then(|d| text(*d, kAudioDevicePropertyDeviceUID));
    let id = if wanted.is_empty() { usual().unwrap_or_default() } else { wanted.to_owned() };
    let there = devices(kind).iter().any(|d| d.id == id);
    there.then_some(id).ok_or_else(|| if wanted.is_empty() { "There is no sound device." } else { "This sound device is not connected." }.into())
}

/// The programs whose sound can be heard: those with windows, and others that have an icon in the Dock.
pub fn programs() -> Vec<desk::Window> {
    tidy(find_programs)
}

fn find_programs() -> Vec<desk::Window> {
    let mut all = desk::windows();
    for app in NSWorkspace::sharedWorkspace().runningApplications() {
        let process = app.processIdentifier() as u32;
        if app.activationPolicy() == NSApplicationActivationPolicy::Regular
            && process != std::process::id()
            && let Some(program) = desk::program(process).filter(|name| !all.iter().any(|w| w.program == *name))
        {
            all.push(desk::Window { handle: 0, program, title: app.localizedName().map(|n| n.to_string()).unwrap_or_default() });
        }
    }
    all
}

/// A piece of sound, and when it began by the clock of what it came from.
type Piece = (CMTime, Vec<Frame>);

/// Copies what is heard out of a buffer of macOS. Nothing if it is not as it was asked for.
fn piece(buffer: &CMSampleBuffer) -> Option<Piece> {
    let about = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&*buffer.format_description()?).as_ref() }?;
    let (count, channels) = (usize::try_from(unsafe { buffer.num_samples() }).ok()?, about.mChannelsPerFrame as usize);
    if about.mFormatID != kAudioFormatLinearPCM || about.mFormatFlags & kAudioFormatFlagIsFloat == 0 || about.mBitsPerChannel != 32 || about.mSampleRate as u32 != RATE || channels == 0 || count == 0 {
        return None;
    }
    let mut all = vec![0f32; count * channels];
    let copied = unsafe { buffer.data_buffer()?.copy_data_bytes(0, size_of_val(&all[..]), NonNull::new(all.as_mut_ptr())?.cast()) };
    let when = unsafe { buffer.presentation_time_stamp() };
    (copied == 0).then(|| (when, frames(&all, channels, about.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0)))
}

/// The first two channels, or the only one on both sides. `apart`: one whole channel comes after the other.
fn frames(all: &[f32], channels: usize, apart: bool) -> Vec<Frame> {
    let right = channels.min(2) - 1;
    if apart {
        let count = all.len() / channels;
        (0..count).map(|n| [all[n], all[right * count + n]]).collect()
    } else {
        all.chunks_exact(channels).map(|frame| [frame[0], frame[right]]).collect()
    }
}

/// Returns when it should stop, or when there is another to listen to.
pub(crate) fn listen(source: &Source, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>, using: &Mutex<Option<String>>) -> Result<(), String> {
    tidy(|| match source {
        // What Umbercast plays itself is left out, so it does not matter on which device that is.
        Source::Desktop { .. } => hear_programs(None, stop, hear, trouble),
        Source::Program { program, .. } if program.is_empty() => Err("No program is chosen yet.".into()),
        Source::Program { program, .. } => hear_programs(Some(program), stop, hear, trouble),
        Source::Microphone { device } => hear_microphone(device.as_deref().unwrap_or_default(), stop, hear, trouble, using),
        _ => {
            thread::sleep(Duration::from_secs(1));
            Ok(())
        }
    })
}

/// What the program with this name plays or, without one, all of them on every device.
fn hear_programs(wanted: Option<&str>, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>) -> Result<(), String> {
    let full = |e: crate::Error| format!("{}.", crate::say(&e));
    let all = kit::content().map_err(full)?;
    let display = unsafe { all.displays() }.firstObject().ok_or("macOS only gives the sound of programs while there is a display.")?;
    let is = |process: u32| wanted.is_some_and(|wanted| desk::program(process).is_some_and(|name| name.eq_ignore_ascii_case(wanted)));
    let mine: Vec<Retained<SCRunningApplication>> = unsafe { all.applications() }.iter().filter(|app| is(unsafe { app.processID() } as u32)).collect();
    // shortcut: a program that is started a second time is not heard until this one ends. Look for others once somebody does that.
    let processes: Vec<u32> = mine.iter().map(|app| unsafe { app.processID() } as u32).collect();
    let filter = match wanted {
        Some(wanted) if mine.is_empty() => return Err(format!("{wanted} is not running.")),
        Some(_) => unsafe { SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(SCContentFilter::alloc(), &display, &NSArray::from_retained_slice(&mine), &NSArray::new()) },
        None => unsafe { SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new()) },
    };
    let how = unsafe { SCStreamConfiguration::new() };
    unsafe {
        how.setCapturesAudio(true);
        how.setExcludesCurrentProcessAudio(true);
        how.setSampleRate(RATE as isize);
        how.setChannelCount(2);
        // There are always pictures too, which nobody takes: as small and seldom as can be.
        how.setWidth(2);
        how.setHeight(2);
        how.setMinimumFrameInterval(kit::time(1, 1));
    }
    let (tell, came) = channel();
    let stream = Stream::start(&filter, &how, SCStreamOutputType::Audio, move |_, buffer| _ = piece(buffer).map(|piece| tell.send(piece))).map_err(full)?;
    *trouble.lock().unwrap() = None;
    follow(&came, stop, Some, hear, || !stream.ended() && (wanted.is_none() || processes.iter().all(|p| is(*p))));
    Ok(())
}

/// Hands on each piece that comes, for as long as it should and `good` says so. `turn` gives its time by the Mac's own clock.
fn follow(came: &Receiver<Piece>, stop: &AtomicBool, turn: impl Fn(CMTime) -> Option<CMTime>, hear: &mut impl FnMut(&[Frame], i64), good: impl Fn() -> bool) {
    let mut looked = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        match came.recv_timeout(BEAT) {
            Ok((when, frames)) => {
                if let Some(when) = tidy(|| turn(when)).and_then(kit::counter) {
                    hear(&frames, clock::sample(clock::from_counter(when)));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if looked.elapsed() > LOOK {
            looked = Instant::now();
            if !tidy(&good) {
                return;
            }
        }
    }
}

define_class!(
    // `NSObject` asks nothing of those that are made of it, and `Ear` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Sender<Piece>]
    struct Ear;

    unsafe impl NSObjectProtocol for Ear {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for Ear {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn came(&self, _: &AVCaptureOutput, buffer: &CMSampleBuffer, _: &AVCaptureConnection) {
            _ = piece(buffer).map(|piece| self.ivars().send(piece));
        }
    }
);

/// Whether the user lets Umbercast hear microphones. The first time, macOS asks them.
fn may_hear() -> Result<(), String> {
    static ASKED: Once = Once::new();
    let sound = unsafe { AVMediaTypeAudio }.ok_or("macOS has no microphones.")?;
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(sound) } {
        AVAuthorizationStatus::Authorized => Ok(()),
        AVAuthorizationStatus::NotDetermined => {
            ASKED.call_once(|| unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(sound, &RcBlock::new(|_: Bool| {})) });
            Err("macOS asks you whether Umbercast may hear the microphone.".into())
        }
        _ => Err("macOS does not let Umbercast hear microphones. Allow it in the System Settings under Privacy & Security > Microphone.".into()),
    }
}

fn hear_microphone(wanted: &str, stop: &AtomicBool, hear: &mut impl FnMut(&[Frame], i64), trouble: &Mutex<Option<String>>, using: &Mutex<Option<String>>) -> Result<(), String> {
    let mine = find(Kind::Microphone, wanted)?;
    may_hear()?;
    let (tell, came) = channel();
    let ear: Retained<Ear> = unsafe { msg_send![super(Ear::alloc().set_ivars(tell)), init] };
    let full = |e: Retained<objc2_foundation::NSError>| format!("{}.", crate::say(&said(&e)));
    let session = unsafe { AVCaptureSession::new() };
    let output = unsafe { AVCaptureAudioDataOutput::new() };
    let queue = DispatchQueue::new("Umbercast", None);
    unsafe {
        // The sound devices of macOS have the same names here.
        let device = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(&mine)).ok_or("This sound device cannot be recorded.")?;
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device).map_err(full)?;
        output.setAudioSettings(Some(&settings()));
        output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*ear)), Some(&queue));
        if !session.canAddInput(&input) || !session.canAddOutput(&output) {
            return Err("This sound device cannot be recorded.".into());
        }
        session.addInput(&input);
        session.addOutput(&output);
        session.startRunning();
    }
    *using.lock().unwrap() = Some(mine.clone());
    *trouble.lock().unwrap() = None;
    let own = unsafe { CMClock::host_time_clock() };
    // Each microphone has a clock of its own.
    let turn = |when| Some(unsafe { CMSyncConvertTime(when, session.synchronizationClock()?.as_ref(), own.as_ref()) });
    follow(&came, stop, turn, hear, || find(Kind::Microphone, wanted).is_ok_and(|now| now == mine));
    unsafe {
        session.stopRunning();
        output.setSampleBufferDelegate_queue(None, None);
    }
    Ok(())
}

/// Numbers as Umbercast has them, and as many channels as the microphone.
fn settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    let all: [(Option<&NSString>, Retained<NSNumber>); 6] = unsafe {
        [
            (AVFormatIDKey, NSNumber::new_u32(kAudioFormatLinearPCM)),
            (AVSampleRateKey, NSNumber::new_f64(f64::from(RATE))),
            (AVLinearPCMBitDepthKey, NSNumber::new_i32(32)),
            (AVLinearPCMIsFloatKey, NSNumber::new_bool(true)),
            (AVLinearPCMIsNonInterleaved, NSNumber::new_bool(false)),
            (AVLinearPCMIsBigEndianKey, NSNumber::new_bool(false)),
        ]
    };
    let (keys, values): (Vec<&NSString>, Vec<Retained<AnyObject>>) = all.into_iter().filter_map(|(key, value)| Some((key?, Retained::into_super(Retained::into_super(Retained::into_super(value)))))).unzip();
    NSDictionary::from_retained_objects(&keys, &values)
}

/// What an audio queue asks for more. It stays where it is until the queue is gone.
struct Given<'a> {
    now: &'a Mutex<Playing>,
    device: &'a str,
    count: Mutex<i64>,
}

unsafe extern "C-unwind" fn fill(given: *mut c_void, queue: AudioQueueRef, buffer: AudioQueueBufferRef) {
    let given = unsafe { &*given.cast::<Given<'_>>() };
    let mut count = given.count.lock().unwrap();
    let mut out = [[0.0; 2]; PIECE as usize];
    {
        let mut now = given.now.lock().unwrap();
        // It asks as soon as so much of what it had is played.
        now.played = (*count + i64::from(PIECE) - i64::from(FILLED), clock::sample(clock::now()));
        if now.device.is_none() {
            now.device = Some(given.device.to_owned());
        }
        now.line.take(*count, &mut out);
    }
    *count += i64::from(PIECE);
    unsafe {
        let to = &mut *buffer;
        to.mAudioData.cast::<Frame>().as_ptr().copy_from_nonoverlapping(out.as_ptr(), out.len());
        to.mAudioDataByteSize = size_of_val(&out) as u32;
        // If it cannot take it, it is about to end.
        AudioQueueEnqueueBuffer(queue, buffer, 0, ptr::null());
    }
}

/// The queue, which plays nothing any more once this is dropped.
struct Queue(AudioQueueRef);

impl Drop for Queue {
    fn drop(&mut self) {
        // At once: it asks for nothing more when this has returned.
        unsafe { AudioQueueDispose(self.0, true) };
    }
}

/// Plays what is in the line of `now` until it should stop, or until there is another device to play on.
pub(crate) fn play(wanted: &str, stop: &AtomicBool, now: &Mutex<Playing>, trouble: &Mutex<Option<String>>) -> Result<(), String> {
    let mine = find(Kind::Desktop, wanted)?;
    let good = |code: i32| if code == 0 { Ok(()) } else { Err(format!("This sound device cannot be played on (error {code}).")) };
    let mut how = AudioStreamBasicDescription {
        mSampleRate: f64::from(RATE),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: FRAME as u32,
        mFramesPerPacket: 1,
        mBytesPerFrame: FRAME as u32,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    let given = Given { now, device: &mine, count: Mutex::new(0) };
    let mut queue: AudioQueueRef = ptr::null_mut();
    unsafe {
        good(AudioQueueNewOutput(NonNull::from(&mut how), Some(fill), (&raw const given).cast_mut().cast(), None, None, 0, NonNull::from(&mut queue)))?;
    }
    let queue = Queue(queue);
    let id = CFString::from_str(&mine);
    let mut id: *const CFString = &*id;
    unsafe {
        good(AudioQueueSetProperty(queue.0, kAudioQueueProperty_CurrentDevice, NonNull::from(&mut id).cast(), size_of::<*const CFString>() as u32))?;
        for _ in 0..FILLED / PIECE {
            let mut buffer: AudioQueueBufferRef = ptr::null_mut();
            good(AudioQueueAllocateBuffer(queue.0, PIECE * FRAME as u32, NonNull::from(&mut buffer)))?;
            fill((&raw const given).cast_mut().cast(), queue.0, buffer);
        }
        good(AudioQueueStart(queue.0, ptr::null()))?;
    }
    *trouble.lock().unwrap() = None;
    let mut looked = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(BEAT / 4);
        if looked.elapsed() > LOOK {
            looked = Instant::now();
            if tidy(|| find(Kind::Desktop, wanted))? != mine {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;

    use super::*;
    use crate::sound::{Listener, Player};

    #[test]
    fn one_channel_is_heard_on_both_sides() {
        let all = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        assert_eq!(frames(&all[..2], 1, false), [[1.0, 1.0], [2.0, 2.0]]);
        assert_eq!((frames(&all, 2, false), frames(&all, 2, true)), (vec![[1.0, 2.0], [3.0, 4.0], [5.0, 6.0]], vec![[1.0, 4.0], [2.0, 5.0], [3.0, 6.0]]));
        assert_eq!((frames(&all, 3, false), frames(&all, 3, true)), (vec![[1.0, 2.0], [4.0, 5.0]], vec![[1.0, 3.0], [2.0, 4.0]]));
        assert_eq!(frames(&all[..2], 1, true), [[1.0, 1.0], [2.0, 2.0]]);
    }

    /// How loud a tone is in each hundredth of a second, from 0 to 1: on average, and where it is the least. Not in all at
    /// once, since what is played gets a little faster and slower to stay in time.
    fn loud(sound: &[Frame], tone: f64) -> (f64, f64) {
        let all: Vec<f64> = sound.as_chunks::<480>().0.iter().map(|part| strength(part, tone)).collect();
        (all.iter().sum::<f64>() / all.len() as f64, all.into_iter().fold(1.0, f64::min))
    }

    fn strength(sound: &[Frame], tone: f64) -> f64 {
        let turn = |n: usize| (n as f64 * tone * std::f64::consts::TAU / f64::from(RATE)).sin_cos();
        let (sin, cos) = sound.iter().enumerate().fold((0.0, 0.0), |(s, c), (n, f)| (s + f64::from(f[0]) * turn(n).0, c + f64::from(f[0]) * turn(n).1));
        sin.hypot(cos) * 2.0 / sound.len() as f64
    }

    type Heard = Arc<Mutex<Vec<(i64, Vec<Frame>)>>>;

    fn start(source: Source) -> (Listener, Heard) {
        let heard = Heard::default();
        let to = heard.clone();
        (Listener::start(source, move |frames, at| to.lock().unwrap().push((at, frames.to_vec()))), heard)
    }

    /// The last second that was heard, which has to be without holes, and just now.
    fn last(name: &str, heard: &Heard) -> Vec<Frame> {
        let heard = heard.lock().unwrap();
        let (at, last) = heard.last().unwrap_or_else(|| panic!("{name}: nothing was heard"));
        let late = clock::sample(clock::now()) - at - last.len() as i64;
        println!("{name}: {late} samples late, {} pieces of {}", heard.len(), last.len());
        assert!((-480..14_400).contains(&late), "{name} is {late} samples late");
        let mut next = None;
        for (at, frames) in heard.iter().rev().take(40).rev() {
            assert!(next.is_none_or(|next: i64| (next - at).abs() < 48), "{name}: a piece at {at} and not at {next:?}");
            next = Some(at + frames.len() as i64);
        }
        let sound: Vec<Frame> = heard.iter().flat_map(|(_, f)| f).copied().collect();
        sound[sound.len().checked_sub(RATE as usize).unwrap_or_else(|| panic!("{name}: only {} samples", sound.len()))..].to_vec()
    }

    /// Plays a tone on the Mac's speakers with FFmpeg's player, or as another program.
    fn tone(program: &str, hertz: u32) -> Child {
        let file = std::env::temp_dir().join(format!("umbercast-tone-{hertz}.wav"));
        let made = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("sine=f={hertz}:r=48000:d=60,volume=2"), "-ac", "2"]).arg(&file).status().unwrap();
        assert!(made.success());
        Command::new(program).arg(&file).stdin(Stdio::null()).spawn().unwrap()
    }

    #[test]
    #[ignore = "plays tones: run it on a Mac of its own"]
    fn the_desktop_is_heard_and_what_umbercast_plays_is_not() {
        let mut one = tone("afplay", 1000);
        let desktop = start(Source::Desktop { device: None });
        let player = Player::start(String::new());
        let begun = clock::sample(clock::now());
        let mut n = 0;
        while n < i64::from(RATE) * 6 {
            let block: Vec<Frame> = (n..n + 480).map(|n| [((n * 3000) as f64 * std::f64::consts::TAU / f64::from(RATE)).sin() as f32 * 0.2; 2]).collect();
            player.play(&block, begun + n);
            n += 480;
            clock::rest(Duration::from_millis(((begun + n - clock::sample(clock::now())) * 1000 / i64::from(RATE)).max(0) as u64));
        }
        assert_eq!((desktop.0.trouble(), player.trouble()), (None, None));
        assert!(player.device().is_some());
        let sound = last("desktop", &desktop.1);
        let much = [1000.0, 3000.0].map(|t| loud(&sound, t));
        assert!(much[0].1 > 0.1 && much[1].0 < 0.01, "{much:?}");
        _ = one.kill();
        _ = one.wait();
    }

    /// The Mac's microphone is a device that plays back what is played on it, so this is heard from one end to the other.
    #[test]
    #[ignore = "records: run it on a Mac of its own, with BlackHole as its speaker and microphone"]
    fn a_microphone_is_heard_in_time() {
        crate::again(|| {
            let player = Player::start(String::new());
            let microphone = start(Source::Microphone { device: None });
            // It is given a while before it is due: this is about the devices, and not about how busy this Mac is.
            let ahead = i64::from(RATE) / 10;
            let begun = clock::sample(clock::now()) + ahead;
            let mut n = 0;
            while n < i64::from(RATE) * 6 {
                let block: Vec<Frame> = (n..n + 480).map(|n| [((n * 3000) as f64 * std::f64::consts::TAU / f64::from(RATE)).sin() as f32 * 0.2; 2]).collect();
                player.play(&block, begun + n);
                n += 480;
                clock::rest(Duration::from_millis(((begun + n - ahead - clock::sample(clock::now())) * 1000 / i64::from(RATE)).max(0) as u64));
            }
            assert_eq!((microphone.0.trouble(), player.trouble()), (None, None));
            assert!(microphone.0.device().is_some());
            let sound = last("microphone", &microphone.1);
            // Which hundredths of a second are not as loud as they were played, how loud they are, and how much silence is in them.
            let about = |(n, part): (usize, &[Frame; 480])| (n, strength(part, 3000.0), part.iter().filter(|f| f[0] == 0.0).count());
            let weak: Vec<_> = sound.as_chunks::<480>().0.iter().enumerate().map(about).filter(|part| part.1 < 0.1).collect();
            assert!(!sound.is_empty() && weak.is_empty(), "{weak:?}");
        });
    }
}
