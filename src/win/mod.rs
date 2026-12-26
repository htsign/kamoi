//! Everything that talks to Windows.

pub mod actions;
pub mod admin;
pub mod autostart;
mod dim;
pub mod engine;
pub mod picker;
pub mod popup;
mod size_tip;
mod tray;
pub mod windows;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, FindWindowW, GetCursorPos, GetWindowTextW, MSGFLT_ALLOW, PostMessageW, WM_CLOSE,
};

use crate::geometry::Rect;

/// A NUL-terminated UTF-16 copy of `s`.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The text of a buffer up to its NUL.
fn from_wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Rect::new(r.left, r.top, r.right, r.bottom)
    }
}

fn cursor() -> POINT {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    p
}

/// The window of the resident process, if it runs.
fn engine_window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(wide(engine::CLASS).as_ptr(), std::ptr::null()) };
    (!hwnd.is_null()).then_some(hwnd)
}

pub fn engine_runs() -> bool {
    engine_window().is_some()
}

/// Whether the resident process has administrator rights; `None` if it does not run. It says so in the title of its window, which
/// any process may read, unlike its token.
pub fn engine_is_elevated() -> Option<bool> {
    let mut buf = [0u16; 32];
    let hwnd = engine_window()?;
    unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    Some(from_wide(&buf) == engine::ELEVATED_TITLE)
}

/// Lets a message through to a window of ours from processes with lesser rights. Without it, what they send to an elevated process
/// is dropped: our own settings window's messages, and Explorer's about the notification area.
pub fn accept(hwnd: HWND, message: u32) {
    unsafe { ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, std::ptr::null_mut()) };
}

/// Tells the resident process that the settings file has changed.
pub fn tell_engine_to_reload() {
    if let Some(hwnd) = engine_window() {
        unsafe { PostMessageW(hwnd, engine::WM_RELOAD, 0, 0) };
    }
}

/// Starts this program once more with `arg`.
pub fn spawn_self(arg: &str) -> Result<std::process::Child, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe).arg(arg).spawn().map_err(|e| e.to_string())
}

/// The settings window, if it is open.
pub fn settings_window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(std::ptr::null(), wide(crate::settings_ui::TITLE).as_ptr()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// An open desktop menu, which has a process of its own.
fn menu_window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(wide(popup::CLASS).as_ptr(), std::ptr::null()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// Ends the resident process, open desktop menus and the settings window, and waits until all are gone.
pub fn quit() -> Result<(), String> {
    if close(engine_window) && close(menu_window) && close(settings_window) {
        Ok(())
    } else {
        Err("起動中の kamoi を終了できませんでした。".into())
    }
}

/// Asks a window to close and waits until it and its process are gone. Tells whether they are.
fn close(find: fn() -> Option<HWND>) -> bool {
    for _ in 0..50 {
        let Some(hwnd) = find() else {
            // (the window goes a moment before its process does)
            std::thread::sleep(std::time::Duration::from_millis(300));
            return true;
        };
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}
