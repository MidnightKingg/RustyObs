//! ScreenCaptureKit, through which macOS gives the pictures of displays and windows, and what programs play. And what else
//! several parts need of Apple's libraries.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Once};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use dispatch2::DispatchQueue;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, available, define_class, msg_send};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaType};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType};

use super::desk;
use crate::{Result, wrong};

/// macOS did not answer for so long that it never will.
const PATIENCE: Duration = Duration::from_secs(10);

/// Lets go of everything that macOS only lent for this. Threads other than that of the windows never do so on their own,
/// and some of ours run for as long as Umbercast does.
pub(crate) fn tidy<T>(work: impl FnOnce() -> T) -> T {
    autoreleasepool(|_| work())
}

/// Something of Apple's that any thread may use, although Rust cannot know.
pub(crate) struct Free<T>(pub T);

unsafe impl<T> Send for Free<T> {}
unsafe impl<T> Sync for Free<T> {}

pub(crate) fn said(e: &NSError) -> crate::Error {
    wrong(e.localizedDescription())
}

/// `time` in seconds, as a part of `parts`.
pub(crate) fn time(value: i64, parts: i32) -> CMTime {
    CMTime { value, timescale: parts, flags: CMTimeFlags::Valid, epoch: 0 }
}

/// In the units of `clock`, from when macOS counts. Nothing if it is no time.
pub(crate) fn counter(time: CMTime) -> Option<i64> {
    let CMTime { value, timescale, flags, .. } = time;
    (flags.contains(CMTimeFlags::Valid) && timescale > 0).then(|| (i128::from(value) * i128::from(crate::clock::SECOND) / i128::from(timescale)) as i64)
}

/// Whether the user lets Umbercast use microphones or cameras. The first time macOS asks them, and there is no answer yet.
pub(crate) fn may_use(kind: Option<&AVMediaType>, asked: &Once) -> Option<bool> {
    let Some(kind) = kind else { return Some(false) };
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(kind) } {
        AVAuthorizationStatus::NotDetermined => {
            asked.call_once(|| unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(kind, &RcBlock::new(|_: Bool| {})) });
            None
        }
        said => Some(said == AVAuthorizationStatus::Authorized),
    }
}

/// The displays, windows and programs that there are now. The first time, macOS asks the user whether Umbercast may see them.
pub(crate) fn content() -> Result<Retained<SCShareableContent>> {
    if !desk::may_look() {
        return Err(wrong("macOS does not let Umbercast see and hear what is on this Mac yet. Allow it in the System Settings under Privacy & Security > Screen & System Audio Recording, and start Umbercast again."));
    }
    ask(|done| unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, false, done) })
}

/// The windows of Umbercast itself. For them macOS does not ask the user, if it is not older than this.
pub(crate) fn own() -> Result<Retained<SCShareableContent>> {
    if available!(macos = 14.4) { ask(|done| unsafe { SCShareableContent::getCurrentProcessShareableContentWithCompletionHandler(done) }) } else { content() }
}

fn ask(with: impl FnOnce(&DynBlock<dyn Fn(*mut SCShareableContent, *mut NSError)>)) -> Result<Retained<SCShareableContent>> {
    let (tell, told) = channel();
    with(&RcBlock::new(move |content: *mut SCShareableContent, e: *mut NSError| {
        let content = unsafe { Retained::retain(content) }.map(Free);
        _ = tell.send(content.ok_or_else(|| unsafe { e.as_ref() }.map_or_else(|| wrong("macOS does not say why"), said)));
    }));
    told.recv_timeout(PATIENCE).map_err(|_| wrong("macOS does not answer"))?.map(|content| content.0)
}

/// What takes the pictures and sounds. It is called by one thread at a time.
type Take = Box<dyn FnMut(&SCStream, &CMSampleBuffer)>;

struct Way {
    take: RefCell<Take>,
    ended: Arc<AtomicBool>,
}

define_class!(
    // `NSObject` asks nothing of those that are made of it, and `Out` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Way]
    struct Out;

    unsafe impl NSObjectProtocol for Out {}

    unsafe impl SCStreamOutput for Out {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn came(&self, stream: &SCStream, buffer: &CMSampleBuffer, _: SCStreamOutputType) {
            if !self.ivars().ended.load(Ordering::Relaxed) {
                (self.ivars().take.borrow_mut())(stream, buffer);
            }
        }
    }

    unsafe impl SCStreamDelegate for Out {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, _: &NSError) {
            self.ivars().ended.store(true, Ordering::Relaxed);
        }
    }
);

/// Pictures or sounds, until this is dropped.
pub(crate) struct Stream {
    stream: Retained<SCStream>,
    out: Retained<Out>,
    ended: Arc<AtomicBool>,
}

unsafe impl Send for Stream {}

impl Stream {
    /// `take` gets each picture or, with `Audio`, each sound.
    pub fn start(filter: &SCContentFilter, how: &SCStreamConfiguration, kind: SCStreamOutputType, take: impl FnMut(&SCStream, &CMSampleBuffer) + Send + 'static) -> Result<Self> {
        let ended = Arc::<AtomicBool>::default();
        let out = Out::alloc().set_ivars(Way { take: RefCell::new(Box::new(take)), ended: ended.clone() });
        let out: Retained<Out> = unsafe { msg_send![super(out), init] };
        let stream = unsafe { SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), filter, how, Some(ProtocolObject::from_ref(&*out))) };
        let this = Self { stream, out, ended };
        let queue = DispatchQueue::new("Umbercast", None);
        unsafe { this.stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*this.out), kind, Some(&queue)) }.map_err(|e| said(&e))?;
        let (tell, told) = channel();
        let done = RcBlock::new(move |e: *mut NSError| _ = tell.send(unsafe { e.as_ref() }.map_or(Ok(()), |e| Err(said(e)))));
        unsafe { this.stream.startCaptureWithCompletionHandler(Some(&done)) };
        told.recv_timeout(PATIENCE).map_err(|_| wrong("macOS does not answer"))??;
        Ok(this)
    }

    /// macOS has ended it: what it was of is gone, or the user did it in the menu bar.
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
        // What takes the pictures has to stay until the last one has come.
        let kept = Free((self.stream.clone(), self.out.clone()));
        let done = RcBlock::new(move |_: *mut NSError| _ = &kept);
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
    }
}
