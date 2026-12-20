//! Everything that talks to Windows.

pub mod autostart;
mod dim;
pub mod engine;
pub mod picker;
mod size_tip;
mod tray;
pub mod windows;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetCursorPos, PostMessageW, WM_CLOSE};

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

/// Tells the resident process that the settings file has changed.
pub fn tell_engine_to_reload() {
    if let Some(hwnd) = engine_window() {
        unsafe { PostMessageW(hwnd, engine::WM_RELOAD, 0, 0) };
    }
}

/// Starts this program once more with `arg`.
pub fn spawn_self(arg: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe).arg(arg).spawn().map(drop).map_err(|e| e.to_string())
}

/// The settings window, if it is open.
pub fn settings_window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(std::ptr::null(), wide(crate::settings_ui::TITLE).as_ptr()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// Ends the resident process and the settings window, and waits until both are gone.
pub fn quit() -> Result<(), String> {
    for _ in 0..50 {
        let open: Vec<HWND> = [engine_window(), settings_window()].into_iter().flatten().collect();
        if open.is_empty() {
            // (the window goes a moment before its process does)
            std::thread::sleep(std::time::Duration::from_millis(300));
            return Ok(());
        }
        for hwnd in open {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err("起動中の snapfade を終了できませんでした。".into())
}
