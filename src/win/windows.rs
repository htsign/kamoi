//! Questions about other programs' windows. None of them sends a message to the window, so a hung program cannot hold us up.

use std::ffi::c_void;
use std::mem::{size_of, transmute};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetLayeredWindowAttributes, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, LWA_ALPHA, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows_sys::core::BOOL;

use super::{from_wide, wide};
use crate::geometry::Rect;

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

pub fn is_ours(hwnd: HWND) -> bool {
    process_id(hwnd) == unsafe { GetCurrentProcessId() }
}

/// The rectangle the window occupies, with the invisible part of its borders.
pub fn outer_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0).then(|| r.into())
}

/// The rectangle the user sees: without the invisible resize borders that Windows 10 and later put left, right and below.
pub fn visible_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut r).cast::<c_void>(),
            size_of::<RECT>() as u32,
        )
    };
    let r = Rect::from(r);
    if hr >= 0 && !r.is_empty() { Some(r) } else { outer_rect(hwnd) }
}

/// Minimized, maximized or put in its place by Windows' own snapping: such a window is not moved.
pub fn is_placed_by_windows(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 || is_arranged(hwnd) }
}

/// `IsWindowArranged` has no import library (its documentation says to look it up), and is missing before Windows 10 1903.
fn is_arranged(hwnd: HWND) -> bool {
    type Function = unsafe extern "system" fn(HWND) -> BOOL;
    static FUNCTION: OnceLock<Option<Function>> = OnceLock::new();
    let function = FUNCTION.get_or_init(|| unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        GetProcAddress(user32, c"IsWindowArranged".as_ptr().cast())
            .map(|f| transmute::<unsafe extern "system" fn() -> isize, Function>(f))
    });
    function.is_some_and(|f| unsafe { f(hwnd) } != 0)
}

/// On another virtual desktop, or a suspended Store app: "visible" to the API, but not on the screen.
fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let hr = unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast::<c_void>(), size_of::<u32>() as u32)
    };
    hr >= 0 && cloaked != 0
}

/// All top-level windows, front first.
fn top_level() -> Vec<HWND> {
    unsafe extern "system" fn add(hwnd: HWND, out: LPARAM) -> BOOL {
        unsafe { (*(out as *mut Vec<HWND>)).push(hwnd) };
        1
    }
    let mut out: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(add), (&raw mut out) as LPARAM) };
    out
}

/// A window the user would call one: on the screen, and no overlay, tool window, taskbar or desktop.
fn is_ordinary(hwnd: HWND) -> bool {
    if unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 } {
        return false;
    }
    let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) != 0 {
        return false;
    }
    if ex & WS_EX_LAYERED != 0 {
        let (mut alpha, mut flags) = (0u8, 0u32);
        let known = unsafe { GetLayeredWindowAttributes(hwnd, std::ptr::null_mut(), &mut alpha, &mut flags) } != 0;
        if known && flags & LWA_ALPHA != 0 && alpha == 0 {
            return false;
        }
    }
    !is_cloaked(hwnd) && !is_shell(&class_name(hwnd))
}

/// The desktop, the taskbars and the shell's own full-screen layers.
fn is_shell(class: &str) -> bool {
    is_desktop(class) || matches!(class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow")
}

pub fn is_desktop(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW")
}

/// The rectangles of the windows that `moved` may come to rest against, front first.
pub fn snap_targets(moved: HWND) -> Vec<Rect> {
    top_level()
        .into_iter()
        .filter(|&h| h != moved && is_ordinary(h))
        .filter_map(visible_rect)
        .filter(|r| !r.is_empty())
        .collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Monitor {
    pub handle: HMONITOR,
    pub full: Rect,
    /// Without the taskbar.
    pub work: Rect,
}

pub fn monitor_info(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    (unsafe { GetMonitorInfoW(handle, &mut info) } != 0)
        .then(|| Monitor { handle, full: info.rcMonitor.into(), work: info.rcWork.into() })
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        unsafe { (*(out as *mut Vec<HMONITOR>)).push(monitor) };
        1
    }
    let mut out: Vec<HMONITOR> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(add), (&raw mut out) as LPARAM) };
    out.into_iter().filter_map(monitor_info).collect()
}

/// The program file of the application a top-level window belongs to.
pub fn exe_of(hwnd: HWND) -> Option<String> {
    exe_of_process(app_process(hwnd))
}

/// The frame of a Store app belongs to ApplicationFrameHost.exe, whichever app is in it. The app is the process of the
/// CoreWindow inside.
fn app_process(hwnd: HWND) -> u32 {
    struct Search {
        host: u32,
        app: Option<u32>,
    }
    unsafe extern "system" fn look(child: HWND, search: LPARAM) -> BOOL {
        let search = unsafe { &mut *(search as *mut Search) };
        let pid = process_id(child);
        if pid != search.host && class_name(child) == "Windows.UI.Core.CoreWindow" {
            search.app = Some(pid);
            return 0;
        }
        1
    }
    let host = process_id(hwnd);
    if class_name(hwnd) != "ApplicationFrameWindow" {
        return host;
    }
    let mut search = Search { host, app: None };
    unsafe { EnumChildWindows(hwnd, Some(look), (&raw mut search) as LPARAM) };
    search.app.unwrap_or(host)
}

fn exe_of_process(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

pub struct App {
    pub exe: String,
    /// The title of its front window.
    pub title: String,
}

/// The applications that have a window, sorted by file name.
pub fn running_apps() -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for hwnd in top_level() {
        // (a minimized window is listed too, so `is_ordinary` does not fit here)
        let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if unsafe { IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() }
            || ex & WS_EX_TOOLWINDOW != 0
            || is_ours(hwnd)
            || is_cloaked(hwnd)
            || is_desktop(&class_name(hwnd))
        {
            continue;
        }
        let mut buf = [0u16; 512];
        unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        let title = from_wide(&buf);
        if title.is_empty() {
            continue;
        }
        if let Some(exe) = exe_of(hwnd)
            && !apps.iter().any(|a| a.exe.eq_ignore_ascii_case(&exe))
        {
            apps.push(App { exe, title });
        }
    }
    apps.sort_by_key(|a| crate::config::file_name(&a.exe).to_lowercase());
    apps
}
