//! The keyboard, as Windows knows it. It is only asked about keys that are wanted, so what the user types elsewhere is
//! never seen here.

use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW};

/// What is pressed at one moment.
pub struct Now;

impl Now {
    pub fn look() -> Self {
        Self
    }

    /// Whether a key is down, and whether it was pressed since that was last asked.
    pub fn state(&self, key: u16) -> (bool, bool) {
        let state = unsafe { GetAsyncKeyState(key.into()) };
        (state < 0, state & 1 == 1)
    }
}

/// What is printed on a key.
pub fn printed(key: u16) -> Option<char> {
    // The highest bit says that it is an accent.
    char::from_u32(unsafe { MapVirtualKeyW(key.into(), MAPVK_VK_TO_CHAR) } & 0x7FFF_FFFF)
}
