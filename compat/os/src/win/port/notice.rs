//! Notices of the system: GLib has none on Windows. One icon beside the clock while a notice is
//! up, with the text in a balloon that Windows 10 and 11 show and keep as a notification.
//!
//! Everything runs on the thread of the window, whose loop also brings the clicks.
use crate::win::wide;
use std::{cell::RefCell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, HWND_MESSAGE, IDI_APPLICATION, LoadIconW, RegisterClassW, WM_APP, WM_LBUTTONUP, WNDCLASSW,
        },
    },
};

const CALL: u32 = WM_APP + 1;
/// NIN_BALLOONHIDE, NIN_BALLOONTIMEOUT and NIN_BALLOONUSERCLICK.
const GONE: u32 = 0x403;
const TIMEOUT: u32 = 0x404;
const CLICKED: u32 = 0x405;

struct State {
    window: HWND,
    /// What the notice up is about, and what a click on it does.
    up: Option<(String, Box<dyn FnOnce()>)>,
}
thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, ..Default::default() }
}

/// Copies as much of `text` as fits, ended in zero and without half a character.
fn put(to: &mut [u16], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        let mut pair = [0; 2];
        let units = c.encode_utf16(&mut pair);
        if at + units.len() >= to.len() {
            break;
        }
        to[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    to[at] = 0;
}

unsafe extern "system" fn receive(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message != CALL {
        // SAFETY: the arguments as they came.
        return unsafe { DefWindowProcW(window, message, w, l) };
    }
    match l as u32 {
        CLICKED | WM_LBUTTONUP => {
            if let Some(click) = take(|_| true) {
                click();
            }
        }
        GONE | TIMEOUT => drop(take(|_| true)),
        _ => {}
    }
    0
}

/// Takes the notice down when `which` says so of what it is about.
fn take(which: impl Fn(&str) -> bool) -> Option<Box<dyn FnOnce()>> {
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        let (_, click) = state.up.take_if(|(about, _)| which(about))?;
        // SAFETY: names the icon this window added.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &data(state.window)) };
        Some(click)
    })
}

fn window() -> Option<HWND> {
    if let Some(window) = STATE.with_borrow(|s| s.as_ref().map(|s| s.window)) {
        return Some(window);
    }
    let name = wide("WyssConsoleNotices");
    // SAFETY: a class and a window without a screen, both of this program, that live as long as it.
    let window = unsafe {
        let program = GetModuleHandleW(null_mut());
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(receive), hInstance: program, lpszClassName: name.as_ptr(), ..Default::default() });
        CreateWindowExW(0, name.as_ptr(), name.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), program, null_mut())
    };
    if window.is_null() {
        return None;
    }
    STATE.set(Some(State { window, up: None }));
    Some(window)
}

/// Shows a notice about `about`, in place of the one that is up. `click` runs if it is pressed.
pub fn show(about: &str, title: &str, text: &str, click: impl FnOnce() + 'static) -> bool {
    let Some(window) = window() else { return false };
    drop(take(|_| true));
    let mut data = data(window);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_INFO;
    data.uCallbackMessage = CALL;
    data.dwInfoFlags = NIIF_USER | NIIF_RESPECT_QUIET_TIME;
    put(&mut data.szTip, "Wyss Console");
    put(&mut data.szInfoTitle, title);
    // An empty text would take the balloon down instead of showing it.
    put(&mut data.szInfo, if text.is_empty() { " " } else { text });
    // SAFETY: icon 1 of this program, or the plain one of the system; `data` is complete.
    let shown = unsafe {
        let own = LoadIconW(GetModuleHandleW(null_mut()), 1 as *const u16);
        data.hIcon = if own.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { own };
        data.hBalloonIcon = data.hIcon;
        Shell_NotifyIconW(NIM_ADD, &data) != 0
    };
    if shown {
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.up = Some((about.to_owned(), Box::new(click)));
            }
        });
    }
    shown
}

/// Takes down the notice about `about`, or any with `None`.
pub fn withdraw(about: Option<&str>) {
    drop(take(|up| about.is_none_or(|about| about == up)));
}

#[cfg(test)]
mod tests {
    use super::put;
    #[test]
    fn a_long_text_is_cut_at_a_whole_character_and_ends_in_zero() {
        let mut to = [7u16; 4];
        put(&mut to, "ab🙂c");
        assert_eq!(to, ['a' as u16, 'b' as u16, 0, 7]);
        put(&mut to, "á");
        assert_eq!(to[..2], ['á' as u16, 0]);
    }

    /// Needs a desktop with a taskbar, and shows a notice there.
    #[test]
    #[ignore = "shows a notice on the desktop"]
    fn a_notice_goes_up_and_comes_down() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
        assert!(super::show("one", "Wyss Console", "Prueba de avisos, podés ignorarla", || ()));
        let up = || super::STATE.with_borrow(|s| s.as_ref().is_some_and(|s| s.up.is_some()));
        let start = std::time::Instant::now();
        while up() && start.elapsed().as_secs() < 12 {
            let mut message = MSG::default();
            // SAFETY: a local message of this thread.
            unsafe {
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        eprintln!("the system took it down: {} after {:?}", !up(), start.elapsed());
        super::withdraw(Some("another"));
        super::withdraw(Some("one"));
        assert!(!up());
    }
}
