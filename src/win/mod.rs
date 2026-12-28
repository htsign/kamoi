//! Everything that talks to Windows.

pub mod actions;
pub mod admin;
pub mod autostart;
mod desktop_click;
mod dim;
pub mod engine;
pub mod picker;
pub mod popup;
mod size_tip;
mod tray;
pub mod windows;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use ::windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use ::windows::Win32::System::Com::{COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, FindWindowW, GetCursorPos, GetWindowTextW, GetWindowThreadProcessId, MSGFLT_ALLOW,
    PostMessageW, RegisterClassW, WM_CLOSE, WNDCLASSW, WS_POPUP,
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

/// COM on this thread, for as long as the value lives.
struct Com(bool);

impl Com {
    /// In a single-threaded apartment.
    fn new() -> Self {
        Self::initialize(COINIT_APARTMENTTHREADED)
    }

    /// In the multithreaded apartment.
    fn multithreaded() -> Self {
        Self::initialize(COINIT_MULTITHREADED)
    }

    fn initialize(flavour: COINIT) -> Self {
        // (RPC_E_CHANGED_MODE: the thread has COM already in the other flavour, which serves as well but is not ours to end)
        Com(unsafe { CoInitializeEx(None, flavour) } != RPC_E_CHANGED_MODE)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn cursor() -> POINT {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    p
}

/// Registers a window class and creates a window of it that is never shown.
fn hidden_window(
    class: &str,
    title: Option<&str>,
    wndproc: extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> Result<HWND, String> {
    let class = wide(class);
    let title = title.map(wide);
    let title = title.as_ref().map_or(std::ptr::null(), |title| title.as_ptr());
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default() };
        RegisterClassW(&wc);
        // (a hidden top-level window, not a message-only one: those get no broadcasts such as WM_DISPLAYCHANGE)
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title,
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(hwnd)
    }
}

/// A window with the class name, of any process.
fn window_of_class(class: &str) -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(wide(class).as_ptr(), std::ptr::null()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// The window of the resident process, if it runs.
fn engine_window() -> Option<HWND> {
    window_of_class(engine::CLASS)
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

/// Starts this program once more with `args`.
pub fn spawn_self(args: &[&str]) -> Result<std::process::Child, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe).args(args).spawn().map_err(|e| e.to_string())
}

/// The settings window, if it is open.
pub fn settings_window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(std::ptr::null(), wide(crate::settings_ui::TITLE).as_ptr()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// An open desktop menu, which has a process of its own.
fn menu_window() -> Option<HWND> {
    window_of_class(popup::CLASS)
}

/// Closes every open desktop menu but the one of the window `keep`, which may be null. Their processes then end by themselves,
/// unless they have something to report.
fn dismiss_menus(keep: HWND) {
    for hwnd in windows::top_level() {
        if hwnd != keep && windows::class_name(hwnd) == popup::CLASS {
            unsafe { PostMessageW(hwnd, popup::WM_DISMISS, 0, 0) };
        }
    }
}

/// A mutex that exists while a `--quit` runs.
const QUITTING: &str = r"Local\kamoi.quit";

/// Whether a `--quit` runs: a request to close a window is then taken to come from it, not from the user.
pub fn is_quitting() -> bool {
    let name = wide(QUITTING);
    let mutex = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if mutex.is_null() {
        // (that of a `--quit` with other rights may not be opened, but it is there)
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    drop(unsafe { OwnedHandle::from_raw_handle(mutex) });
    true
}

/// A mutex with the name, which exists as long as a handle to it does.
fn named_mutex(name: &str) -> Option<OwnedHandle> {
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr()) };
    (!mutex.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(mutex) })
}

/// Ends the resident process, open desktop menus and the settings window, and waits until all are gone.
pub fn quit() -> Result<(), String> {
    let _quitting = named_mutex(QUITTING);
    if close(engine_window) && close(menu_window) && close(settings_window) {
        Ok(())
    } else {
        Err("起動中の kamoi を終了できませんでした。".into())
    }
}

/// Asks the windows that `find` gives to close and waits until they and their processes are gone. Tells whether they are.
fn close(find: fn() -> Option<HWND>) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Some(hwnd) = find() {
        // (both taken before the window goes, which is a moment before its process does)
        let owner = owner_of(hwnd);
        let same_window = || owner.is_some() && owner_of(hwnd) == owner;
        let process = owner.and_then(|(_, id)| open_process(id, PROCESS_SYNCHRONIZE));
        loop {
            // (the handle of a window that is gone may be another window's by now)
            if same_window() {
                unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
            }
            // (the process tells for certain that it is gone, which the window does not)
            let gone = match &process {
                Some(process) => unsafe { WaitForSingleObject(process.as_raw_handle(), 100) == WAIT_OBJECT_0 },
                None => {
                    std::thread::sleep(Duration::from_millis(100));
                    !same_window()
                }
            };
            if gone {
                break;
            }
            if Instant::now() >= deadline {
                return false;
            }
        }
        if process.is_none() {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    true
}

/// The thread and the process that a window belongs to; `None` if there is no such window.
fn owner_of(hwnd: HWND) -> Option<(u32, u32)> {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut process) };
    (thread != 0).then_some((thread, process))
}

/// A handle to the process with the ID, with the access asked for.
fn open_process(id: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<OwnedHandle> {
    unsafe {
        let process = OpenProcess(access, 0, id);
        (!process.is_null()).then(|| OwnedHandle::from_raw_handle(process))
    }
}
