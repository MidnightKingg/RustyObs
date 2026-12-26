//! The keyboard, as macOS knows it. It is asked key by key, and only for those that are wanted, so what the user types
//! elsewhere is never seen here.

use std::sync::Once;

use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGMouseButton, CGPreflightListenEventAccess, CGRequestListenEventAccess};

pub use crate::signs::printed;

/// What is pressed at one moment.
pub struct Now(());

impl Now {
    /// While another program is in front, macOS only tells this to those that the user allows it. The first time, it asks.
    pub fn look() -> Self {
        static ASKED: Once = Once::new();
        ASKED.call_once(|| _ = CGPreflightListenEventAccess() || CGRequestListenEventAccess());
        Self(())
    }

    /// Whether a key is down. That it was, for a moment since the last time, is not known here.
    pub fn state(&self, key: u16) -> (bool, bool) {
        let all = CGEventSourceStateID::CombinedSessionState;
        let button = match key {
            0x04 => 2,
            0x05 => 3,
            0x06 => 4,
            _ => 0,
        };
        let down = |code: u16| CGEventSource::key_state(all, code);
        (button > 0 && CGEventSource::button_state(all, CGMouseButton(button)) || KEYS.iter().any(|(known, code)| *known == key && down(*code)), false)
    }
}

/// Windows' numbers of keys, and the places that they have on Apple's keyboards. Ctrl is Control, Alt is Option, and the
/// Windows key is Command. Caps Lock is not there: for macOS it is a switch, which is down for as long as it is on.
///
/// shortcut: by what is on a keyboard for English. On another, a key is chosen by pressing it all the same, and only called
/// after the one that is in its place there. Ask macOS (UCKeyTranslate) once that bothers somebody.
#[rustfmt::skip]
const KEYS: [(u16, u16); 113] = [
    // Letters and digits.
    (0x41, 0x00), (0x42, 0x0B), (0x43, 0x08), (0x44, 0x02), (0x45, 0x0E), (0x46, 0x03), (0x47, 0x05), (0x48, 0x04), (0x49, 0x22), (0x4A, 0x26), (0x4B, 0x28), (0x4C, 0x25), (0x4D, 0x2E),
    (0x4E, 0x2D), (0x4F, 0x1F), (0x50, 0x23), (0x51, 0x0C), (0x52, 0x0F), (0x53, 0x01), (0x54, 0x11), (0x55, 0x20), (0x56, 0x09), (0x57, 0x0D), (0x58, 0x07), (0x59, 0x10), (0x5A, 0x06),
    (0x30, 0x1D), (0x31, 0x12), (0x32, 0x13), (0x33, 0x14), (0x34, 0x15), (0x35, 0x17), (0x36, 0x16), (0x37, 0x1A), (0x38, 0x1C), (0x39, 0x19),
    // Signs.
    (0xBA, 0x29), (0xBB, 0x18), (0xBC, 0x2B), (0xBD, 0x1B), (0xBE, 0x2F), (0xBF, 0x2C), (0xC0, 0x32), (0xDB, 0x21), (0xDC, 0x2A), (0xDD, 0x1E), (0xDE, 0x27),
    // Enter, Tab, space, Backspace, Esc, Insert, Delete, Home, End, Page Up, Page Down, and the arrows.
    (0x0D, 0x24), (0x0D, 0x4C), (0x09, 0x30), (0x20, 0x31), (0x08, 0x33), (0x1B, 0x35), (0x2D, 0x72), (0x2E, 0x75), (0x24, 0x73), (0x23, 0x77), (0x21, 0x74), (0x22, 0x79),
    (0x25, 0x7B), (0x27, 0x7C), (0x28, 0x7D), (0x26, 0x7E),
    // F1 to F20.
    (0x70, 0x7A), (0x71, 0x78), (0x72, 0x63), (0x73, 0x76), (0x74, 0x60), (0x75, 0x61), (0x76, 0x62), (0x77, 0x64), (0x78, 0x65), (0x79, 0x6D), (0x7A, 0x67), (0x7B, 0x6F),
    (0x7C, 0x69), (0x7D, 0x6B), (0x7E, 0x71), (0x7F, 0x6A), (0x80, 0x40), (0x81, 0x4F), (0x82, 0x50), (0x83, 0x5A),
    // The digits on the right, and what is around them. Its Clear is where others have Num Lock.
    (0x60, 0x52), (0x61, 0x53), (0x62, 0x54), (0x63, 0x55), (0x64, 0x56), (0x65, 0x57), (0x66, 0x58), (0x67, 0x59), (0x68, 0x5B), (0x69, 0x5C), (0x6A, 0x43), (0x6B, 0x45), (0x6D, 0x4E), (0x6E, 0x41), (0x6F, 0x4B), (0x90, 0x47),
    // Shift, Ctrl and Alt: either of them, the left one, the right one. Then both that have their system's mark.
    (0x10, 0x38), (0x10, 0x3C), (0xA0, 0x38), (0xA1, 0x3C), (0x11, 0x3B), (0x11, 0x3E), (0xA2, 0x3B), (0xA3, 0x3E), (0x12, 0x3A), (0x12, 0x3D), (0xA4, 0x3A), (0xA5, 0x3D), (0x5B, 0x37), (0x5C, 0x36),
];

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use objc2_core_graphics::{CGEvent, CGEventTapLocation};

    use super::*;

    #[test]
    fn no_place_is_that_of_two_keys() {
        for (n, (key, code)) in KEYS.iter().enumerate() {
            // Shift and the left Shift are the same key.
            let other = KEYS[..n].iter().find(|(k, c)| c == code && ![0x10, 0x11, 0x12].contains(k) || (k, c) == (key, code));
            assert_eq!(other, None, "{key:#x}");
        }
    }

    #[test]
    #[ignore = "presses a key: run it on a Mac of its own"]
    fn a_key_that_is_held_is_seen() {
        // F19 and F20 do nothing anywhere.
        let press = |down: bool| CGEvent::post(CGEventTapLocation::HIDEventTap, CGEvent::new_keyboard_event(None, 0x50, down).as_deref());
        let becomes = |wanted: bool| {
            let until = Instant::now() + Duration::from_secs(5);
            while Now::look().state(0x82).0 != wanted {
                assert!(Instant::now() < until, "F19 is not {wanted}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        becomes(false);
        press(true);
        becomes(true);
        assert!(!Now::look().state(0x83).0);
        press(false);
        becomes(false);
    }
}
