//! The icon beside the clock, for a window that is not in the taskbar while it is minimized.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, SetWindowSubclass,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DestroyIcon, DestroyMenu, DestroyWindow, GetSystemMetrics, HICON, HMENU, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    PostMessageW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CONTEXTMENU, WM_NCDESTROY, WM_NULL, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

/// What Windows tells the icon's window with.
const CALLED: u32 = WM_APP + 1;
/// Told for a click on the icon itself.
pub const ICON: u16 = 0;

/// A line of the menu. One without text is a line between others.
#[derive(Clone, Default)]
pub struct Line {
    /// What is told when it is chosen. Not `ICON`.
    pub id: u16,
    pub text: String,
    pub can: bool,
}

struct Inside {
    icon: HICON,
    /// What is said when the pointer is on it.
    tip: RefCell<String>,
    lines: RefCell<Vec<Line>>,
    /// Windows has it in the taskbar.
    there: Cell<bool>,
    /// What Windows says when its taskbar began anew, and has no icons any more.
    anew: u32,
    tell: Box<dyn Fn(u16)>,
}

/// The icon, for as long as somebody has it. For the thread of the window alone.
pub struct Tray {
    window: HWND,
    inside: Rc<Inside>,
}

impl Tray {
    /// `tell` gets what the user chose. It comes with the messages for the windows of this thread.
    pub fn new(tell: impl Fn(u16) + 'static) -> Result<Self> {
        let this = Self::hidden(tell)?;
        this.inside.add(this.window);
        Ok(this)
    }

    /// Everything but the icon in the taskbar.
    fn hidden(tell: impl Fn(u16) + 'static) -> Result<Self> {
        unsafe {
            // Not one for messages alone: that would not hear that the taskbar began anew.
            let window = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None)?;
            let own = GetModuleHandleW(None).and_then(|me| LoadImageW(Some(me.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR));
            let inside = Rc::new(Inside {
                icon: own.map(|icon| HICON(icon.0)).or_else(|_| LoadIconW(None, IDI_APPLICATION)).unwrap_or_default(),
                tip: RefCell::default(),
                lines: RefCell::default(),
                there: Cell::new(false),
                anew: RegisterWindowMessageW(w!("TaskbarCreated")),
                tell: Box::new(tell),
            });
            _ = SetWindowSubclass(window, Some(look), 1, Rc::into_raw(inside.clone()) as usize);
            Ok(Self { window, inside })
        }
    }

    /// Whether the user can see it. If not, a window that hides would be lost.
    pub fn there(&self) -> bool {
        self.inside.there.get()
    }

    /// What it says, and what is in its menu from now on.
    pub fn say(&self, tip: &str, lines: Vec<Line>) {
        self.inside.lines.replace(lines);
        if *self.inside.tip.borrow() != tip {
            self.inside.tip.replace(tip.to_owned());
            if self.there() {
                self.inside.send(self.window, NIM_MODIFY);
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if self.there() {
            self.inside.send(self.window, NIM_DELETE);
        }
        _ = unsafe { DestroyWindow(self.window) };
        // One that Windows lends is not taken away by that.
        _ = unsafe { DestroyIcon(self.inside.icon) };
    }
}

impl Inside {
    fn send(&self, window: HWND, what: NOTIFY_ICON_MESSAGE) -> bool {
        let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP, uCallbackMessage: CALLED, hIcon: self.icon, ..Default::default() };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // The last one stays zero.
        let room = data.szTip.len() - 1;
        data.szTip.iter_mut().zip(self.tip.borrow().encode_utf16().take(room)).for_each(|(to, letter)| *to = letter);
        unsafe { Shell_NotifyIconW(what, &data) }.as_bool()
    }

    fn add(&self, window: HWND) {
        self.there.set(self.send(window, NIM_ADD));
        if self.there.get() {
            self.send(window, NIM_SETVERSION);
        }
    }

    /// Shows the menu at a place on the displays until something is chosen.
    fn choose(&self, window: HWND, (x, y): (i32, i32)) -> Option<u16> {
        // While it is open, the lines can become others.
        let menu = menu(&self.lines.borrow()).ok()?;
        let chosen = unsafe {
            // Otherwise it stays when the user clicks somewhere else, and as long as nothing comes for the window after it.
            _ = SetForegroundWindow(window);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, None, window, None);
            _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            _ = DestroyMenu(menu);
            chosen
        };
        Some(chosen.0 as u16).filter(|id| *id != ICON)
    }
}

fn menu(lines: &[Line]) -> Result<HMENU> {
    let menu = unsafe { CreatePopupMenu()? };
    for line in lines {
        let look = if line.text.is_empty() { MF_SEPARATOR } else if line.can { MF_STRING } else { MF_STRING | MF_GRAYED };
        unsafe { AppendMenuW(menu, look, line.id.into(), &HSTRING::from(&line.text)) }?;
    }
    Ok(menu)
}

unsafe extern "system" fn look(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, inside: usize) -> LRESULT {
    if message == WM_NCDESTROY {
        // Nothing comes after it.
        drop(unsafe { Rc::from_raw(inside as *const Inside) });
        return unsafe { DefSubclassProc(window, message, w, l) };
    }
    // The icon can go while its menu is open.
    let inside = unsafe {
        Rc::increment_strong_count(inside as *const Inside);
        Rc::from_raw(inside as *const Inside)
    };
    if message == CALLED {
        match l.0 as u32 & 0xFFFF {
            // With the pointer, or with Enter and the space bar.
            what if what & !NINF_KEY == NIN_SELECT => (inside.tell)(ICON),
            WM_CONTEXTMENU => {
                if let Some(id) = inside.choose(window, (w.0 as i16 as i32, (w.0 >> 16) as i16 as i32)) {
                    (inside.tell)(id);
                }
            }
            _ => {}
        }
        return LRESULT(0);
    }
    if message == inside.anew {
        let was = inside.there.get();
        // It is said as well when displays get another scale, and then the icon is still there: a second one is refused.
        inside.send(window, NIM_DELETE);
        inside.add(window);
        if was && !inside.there.get() {
            // The window would be lost.
            (inside.tell)(ICON);
        }
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuState, GetMenuStringW, IsWindow, MF_BYPOSITION, SendMessageW};

    use super::*;

    /// Without the icon in the user's taskbar, and without the menu, which would take the keyboard.
    #[test]
    fn a_click_on_the_icon_is_told_and_it_leaves_nothing_behind() {
        let told = Rc::new(RefCell::new(Vec::new()));
        let to = told.clone();
        let tray = Tray::hidden(move |id| to.borrow_mut().push(id)).unwrap();
        assert!(!tray.there());
        let send = |message, l: u32| unsafe { SendMessageW(tray.window, message, Some(WPARAM(0)), Some(LPARAM(l as isize))) };
        // The number of the icon is in the upper half.
        send(CALLED, NIN_SELECT | 1 << 16);
        send(CALLED, NIN_SELECT | NINF_KEY | 1 << 16);
        // The pointer only goes over it.
        send(CALLED, windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE | 1 << 16);
        assert_eq!(*told.borrow(), [ICON, ICON]);
        let window = tray.window;
        drop(tray);
        assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
        assert_eq!(Rc::strong_count(&told), 1, "what it had is let go of");
    }

    #[test]
    fn the_menu_has_the_lines_that_were_said() {
        let line = |id, text: &str, can| Line { id, text: text.into(), can };
        let menu = menu(&[line(3, "Show Umbercast", true), Line::default(), line(4, "Stop Recording", false)]).unwrap();
        let text = |n| {
            let mut text = [0; 64];
            let long = unsafe { GetMenuStringW(menu, n, Some(&mut text), MF_BYPOSITION) };
            String::from_utf16_lossy(&text[..long as usize])
        };
        let is = |n, what: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS| unsafe { GetMenuState(menu, n, MF_BYPOSITION) } & what.0 != 0;
        assert_eq!((unsafe { GetMenuItemCount(Some(menu)) }, text(0).as_str(), text(2).as_str()), (3, "Show Umbercast", "Stop Recording"));
        assert!(is(1, MF_SEPARATOR) && is(2, MF_GRAYED) && !is(0, MF_GRAYED));
        unsafe { DestroyMenu(menu) }.unwrap();
    }
}
