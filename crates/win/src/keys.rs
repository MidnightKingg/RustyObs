//! Keys, also those that are pressed while another program is in front. Windows is only asked about keys
//! that are wanted, so what the user types elsewhere is never seen here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusty_core::keys::{Combo, Held};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW};

/// How often is looked, if anything is wanted, and if nothing is.
const OFTEN: Duration = Duration::from_millis(10);
const SELDOM: Duration = Duration::from_millis(100);

/// Shift, Ctrl, Alt and the Windows keys, also those of one side only.
const HOLDING: [u16; 11] = [0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5];

/// Whether a key is down, and whether it was pressed since that was last asked.
fn state(key: u16) -> (bool, bool) {
    let state = unsafe { GetAsyncKeyState(key.into()) };
    (state < 0, state & 1 == 1)
}

fn held() -> Held {
    let down = |key| state(key).0;
    Held { ctrl: down(0x11), alt: down(0x12), shift: down(0x10), win: down(0x5B) || down(0x5C) }
}

/// What is pressed right now, for whoever chooses keys: the first key that is not only held for others, and
/// not a button that the mouse needs for the window.
pub fn any() -> Option<Combo> {
    // 0x15 to 0x1A, 0x1C to 0x1F and above 0xE4 are signals of keyboards for other scripts, not keys.
    let key = (0x04..=0xE4).filter(|key| !HOLDING.contains(key) && !matches!(key, 0x15..=0x1A | 0x1C..=0x1F)).find(|key| state(*key).0)?;
    Some(Combo { key, held: held() })
}

/// What a combination is called.
pub fn say(combo: Combo) -> String {
    let Held { ctrl, alt, shift, win } = combo.held;
    let mut out = String::new();
    for (on, name) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift"), (win, "Win")] {
        if on {
            out += name;
            out += " + ";
        }
    }
    out + &name(combo.key)
}

fn name(key: u16) -> String {
    let known = match key {
        0x03 => "Break",
        0x04 => "Mouse 3",
        0x05 => "Mouse 4",
        0x06 => "Mouse 5",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x1B => "Esc",
        0x20 => "Space",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2C => "Print Screen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5D => "Menu",
        0x60..=0x69 => return format!("Num {}", key - 0x60),
        0x6A => "Num *",
        0x6B => "Num +",
        0x6D => "Num -",
        0x6E => "Num .",
        0x6F => "Num /",
        0x70..=0x87 => return format!("F{}", key - 0x6F),
        0x90 => "Num Lock",
        0x91 => "Scroll Lock",
        0xA6 => "Browser Back",
        0xA7 => "Browser Forward",
        0xAD => "Volume Mute",
        0xAE => "Volume Down",
        0xAF => "Volume Up",
        0xB0 => "Next Track",
        0xB1 => "Previous Track",
        0xB2 => "Stop Media",
        0xB3 => "Play Media",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    // What is printed on it depends on the keyboard. The highest bit says that it is an accent.
    let printed = char::from_u32(unsafe { MapVirtualKeyW(key.into(), MAPVK_VK_TO_CHAR) } & 0x7FFF_FFFF);
    printed.filter(|c| !c.is_control() && !c.is_whitespace()).map_or_else(|| format!("Key {key}"), |c| c.to_uppercase().collect())
}

/// Looks after some keys for as long as it lives.
pub struct Watch {
    keys: Arc<Mutex<Vec<u16>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

/// The keys that are looked after, and whether they were down the last time.
#[derive(Default)]
struct Known(Vec<(u16, bool)>);

impl Known {
    /// Which of `keys` went down or up. `state` is asked once for each.
    fn look(&mut self, keys: &[u16], state: impl Fn(u16) -> (bool, bool), mut tell: impl FnMut(u16, bool)) {
        self.0.retain(|(key, down)| {
            let wanted = keys.contains(key);
            if !wanted && *down {
                tell(*key, false);
            }
            wanted
        });
        for key in keys {
            let (down, pressed) = state(*key);
            let Some((_, was)) = self.0.iter_mut().find(|(k, _)| k == key) else {
                // One that is down already was pressed for something else, such as choosing it.
                self.0.push((*key, down));
                continue;
            };
            if down != std::mem::replace(was, down) {
                tell(*key, down);
            } else if !down && pressed {
                // Down and up again since the last look.
                tell(*key, true);
                tell(*key, false);
            }
        }
    }
}

impl Watch {
    /// `tell` is called with each of the keys that goes down or up, and what is held then.
    pub fn start(tell: impl Fn(u16, bool, Held) + Send + 'static) -> Self {
        let (keys, stop): (Arc<Mutex<Vec<u16>>>, Arc<AtomicBool>) = Default::default();
        let (mine, ends) = (keys.clone(), stop.clone());
        let worker = thread::spawn(move || {
            let mut known = Known::default();
            while !ends.load(Ordering::Relaxed) {
                let keys = mine.lock().unwrap().clone();
                known.look(&keys, state, |key, down| tell(key, down, held()));
                thread::sleep(if keys.is_empty() { SELDOM } else { OFTEN });
            }
        });
        Self { keys, stop, worker: Some(worker) }
    }

    /// Looks after these from now on.
    pub fn set(&self, keys: Vec<u16>) {
        *self.keys.lock().unwrap() = keys;
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_told_once_when_it_goes_down_and_once_when_it_goes_up() {
        let mut known = Known::default();
        let mut look = |keys: &[u16], state: (bool, bool)| {
            let mut told = Vec::new();
            known.look(keys, |_| state, |key, down| told.push((key, down)));
            told
        };
        assert_eq!(look(&[7], (true, true)), [], "it was down before it was wanted");
        assert_eq!(look(&[7], (false, false)), [(7, false)]);
        assert_eq!(look(&[7], (true, true)), [(7, true)]);
        assert_eq!(look(&[7], (true, true)), [], "it is held");
        assert_eq!(look(&[7], (false, true)), [(7, false)]);
        assert_eq!(look(&[7], (false, true)), [(7, true), (7, false)], "too short to be seen down");
        assert_eq!(look(&[7], (false, false)), []);
        look(&[7], (true, false));
        assert_eq!(look(&[], (true, false)), [(7, false)], "nobody wants it any more");
    }

    #[test]
    fn combinations_have_names() {
        let all = Held { ctrl: true, alt: true, shift: true, win: true };
        assert_eq!(say(Combo { key: 0x7C, held: all }), "Ctrl + Alt + Shift + Win + F13");
        assert_eq!([0x41, 0x35, 0x60, 0x05].map(name), ["A", "5", "Num 0", "Mouse 4"]);
        assert!((1..=0xFE).all(|key| !name(key).is_empty()));
    }
}
