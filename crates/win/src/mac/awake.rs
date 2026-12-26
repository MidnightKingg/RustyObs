//! Keeps the Mac awake.

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

/// Keeps the Mac and its displays awake, for as long as somebody has it. It also keeps macOS from slowing Umbercast down while
/// none of its windows is seen.
pub struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// It is only a sign to give back, and what takes it may be asked by any thread.
unsafe impl Send for Awake {}
unsafe impl Sync for Awake {}

impl Awake {
    /// macOS shows `why` to those who ask what keeps it awake.
    pub fn new(why: &str) -> Self {
        let what = NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled | NSActivityOptions::LatencyCritical;
        Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(what, &NSString::from_str(why)))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}
