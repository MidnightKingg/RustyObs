//! The keyboard, as the X server knows it. It says in one answer which keys are down; only those that are wanted are
//! looked at, so what the user types elsewhere is never seen here.
//!
//! On Wayland no program is told of keys that are meant for another: there it only sees those that are pressed while
//! RustyObs or another program that uses X11 is in front, as most games do.

use std::collections::HashMap;
use std::sync::OnceLock;

use x11rb::connection::Connection;
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::ConnectionExt as _;

use super::desk::{X, x};

/// The pointer that all mice move.
const POINTER: u16 = 2;

/// What is pressed at one moment.
pub struct Now {
    /// A bit for each key, by the number that the X server gives it.
    keys: [u8; 32],
    /// And one for each button of the mouse.
    buttons: u32,
}

impl Now {
    pub fn look() -> Self {
        let look = |x: &X| Some((x.to.query_keymap().ok()?.reply().ok()?.keys, x.to.xinput_xi_query_pointer(x.root, POINTER).ok()?.reply().ok()?.buttons.first().copied()));
        let (keys, buttons) = x().and_then(look).unwrap_or_default();
        Self { keys, buttons: buttons.unwrap_or(0) }
    }

    /// Whether a key is down. That it was, for a moment since the last time, is not known here.
    pub fn state(&self, key: u16) -> (bool, bool) {
        // The buttons that a wheel is for the X server are left out.
        let button = match key {
            0x04 => 2,
            0x05 => 8,
            0x06 => 9,
            _ => 0,
        };
        let down = |code: &u8| self.keys[usize::from(code / 8)] >> (code % 8) & 1 == 1;
        (button > 0 && self.buttons >> button & 1 == 1 || codes().get(&key).is_some_and(|codes| codes.iter().any(down)), false)
    }
}

/// The keys of this keyboard that have one of Windows' numbers. There can be several, as for Shift.
fn codes() -> &'static HashMap<u16, Vec<u8>> {
    static CODES: OnceLock<HashMap<u16, Vec<u8>>> = OnceLock::new();
    CODES.get_or_init(|| {
        // F13 to F24, which keyboards for shortcuts have, go by other names there, such as "Tools". Their places are those of
        // Linux itself, and eight more. <https://github.com/torvalds/linux/blob/master/include/uapi/linux/input-event-codes.h>
        let mut all: HashMap<u16, Vec<u8>> = (0x7C..=0x87).zip((191..).map(|code| vec![code])).collect();
        let ask = |x: &X| {
            let (first, last) = (x.to.setup().min_keycode, x.to.setup().max_keycode);
            Some((first, x.to.get_keyboard_mapping(first, last - first + 1).ok()?.reply().ok()?))
        };
        // shortcut: as the keyboard is when RustyObs begins. Asked again once somebody changes it all the time.
        if let Some((first, map)) = x().and_then(ask) {
            for (code, signs) in (first..=u8::MAX).zip(map.keysyms.chunks(usize::from(map.keysyms_per_keycode.max(1)))) {
                // Alone or with Shift: the row of digits has them only with it on some keyboards.
                for key in signs.iter().take(2).find_map(|sign| numbers(*sign)).into_iter().flatten().filter(|key| *key != 0) {
                    all.entry(key).or_default().push(code);
                }
            }
        }
        all
    })
}

/// Signs on keys, with their numbers.
const SIGNS: [(char, u16); 11] = [(';', 0xBA), ('=', 0xBB), (',', 0xBC), ('-', 0xBD), ('.', 0xBE), ('/', 0xBF), ('`', 0xC0), ('[', 0xDB), ('\\', 0xDC), (']', 0xDD), ('\'', 0xDE)];

/// Windows' numbers for what the X server calls `sign`: of the key itself and, for one that is there twice, of both.
/// <https://www.x.org/releases/X11R7.7/doc/xproto/x11protocol.html#keysym_encoding>
fn numbers(sign: u32) -> Option<[u16; 2]> {
    let letter = u8::try_from(sign).ok().map(char::from);
    let one = match sign {
        0x61..=0x7A => sign as u16 - 0x20,
        0x30..=0x39 => sign as u16,
        0x20 => 0x20,
        0xFF08 => 0x08,
        // With Shift, it is another sign.
        0xFF09 | 0xFE20 => 0x09,
        0xFF0D | 0xFF8D => 0x0D,
        0xFF13 => 0x13,
        0xFF14 => 0x91,
        0xFF1B => 0x1B,
        0xFF50 => 0x24,
        0xFF51 => 0x25,
        0xFF52 => 0x26,
        0xFF53 => 0x27,
        0xFF54 => 0x28,
        0xFF55 => 0x21,
        0xFF56 => 0x22,
        0xFF57 => 0x23,
        0xFF61 => 0x2C,
        0xFF63 => 0x2D,
        0xFFFF => 0x2E,
        0xFF67 => 0x5D,
        0xFF6B => 0x03,
        0xFF7F => 0x90,
        // The digits on the right, by what they are without Num Lock.
        0xFF9E => 0x60,
        0xFF9C => 0x61,
        0xFF99 => 0x62,
        0xFF9B => 0x63,
        0xFF96 => 0x64,
        0xFF9D => 0x65,
        0xFF98 => 0x66,
        0xFF95 => 0x67,
        0xFF97 => 0x68,
        0xFF9A => 0x69,
        0xFFAA => 0x6A,
        0xFFAB => 0x6B,
        0xFFAD => 0x6D,
        0xFF9F => 0x6E,
        0xFFAF => 0x6F,
        0xFFB0..=0xFFB9 => (sign - 0xFFB0) as u16 + 0x60,
        0xFFBE..=0xFFD5 => (sign - 0xFFBE) as u16 + 0x70,
        0xFFE5 => 0x14,
        0xFFE1 => return Some([0x10, 0xA0]),
        0xFFE2 => return Some([0x10, 0xA1]),
        0xFFE3 => return Some([0x11, 0xA2]),
        0xFFE4 => return Some([0x11, 0xA3]),
        0xFFE9 | 0xFFE7 => return Some([0x12, 0xA4]),
        0xFFEA | 0xFFE8 => return Some([0x12, 0xA5]),
        0xFFEB => 0x5B,
        0xFFEC => 0x5C,
        0x1008_FF11 => 0xAE,
        0x1008_FF12 => 0xAD,
        0x1008_FF13 => 0xAF,
        0x1008_FF14 => 0xB3,
        0x1008_FF15 => 0xB2,
        0x1008_FF16 => 0xB1,
        0x1008_FF17 => 0xB0,
        0x1008_FF26 => 0xA6,
        0x1008_FF27 => 0xA7,
        _ => SIGNS.iter().find(|(c, _)| Some(*c) == letter)?.1,
    };
    Some([one, 0])
}

/// What is printed on a key.
pub fn printed(key: u16) -> Option<char> {
    match key {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(key.into()),
        _ => SIGNS.iter().find(|(_, number)| *number == key).map(|(c, _)| *c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_numbers_that_windows_gives_them() {
        // a, 5, F13, Return, the left Shift, 4 on the right with and without Num Lock, and `;`.
        assert_eq!([0x61, 0x35, 0xFFCA, 0xFF0D, 0xFFE1, 0xFFB4, 0xFF96, 0x3B].map(numbers), [[0x41, 0], [0x35, 0], [0x7C, 0], [0x0D, 0], [0x10, 0xA0], [0x64, 0], [0x64, 0], [0xBA, 0]].map(Some));
        assert_eq!((numbers(0xE9), printed(0x51), printed(0xDB), printed(0x70)), (None, Some('Q'), Some('['), None));
    }

    /// Of a display that only the tests have.
    #[test]
    #[ignore = "presses keys: run it on a display of its own"]
    fn a_key_that_is_held_is_seen() {
        use std::process::Command;
        let press = |what: [&str; 2]| assert!(Command::new("xdotool").args(what).status().unwrap().success());
        let all = || [0x41, 0x7C, 0xA2, 0x11, 0x04, 0x05].map(|key| Now::look().state(key).0);
        assert_eq!(all(), [false; 6]);
        for down in [["keydown", "a"], ["keydown", "191"], ["keydown", "Control_L"], ["mousedown", "2"], ["mousedown", "8"]] {
            press(down);
        }
        assert_eq!(all(), [true; 6]);
        for up in [["keyup", "a"], ["keyup", "191"], ["keyup", "Control_L"], ["mouseup", "2"], ["mouseup", "8"]] {
            press(up);
        }
        assert_eq!(all(), [false; 6]);
    }
}
