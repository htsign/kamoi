//! Opens the desktop menu at a double click on the empty space of Explorer's desktop.
//!
//! The mouse comes in as Raw Input, to a window of its own on a thread of its own: there is no hook, and neither the mouse nor
//! the rest of the resident part waits for it. Explorer is asked on yet another thread whether the place is empty, so that the
//! input keeps being read while it answers.

use std::mem::size_of;
use std::sync::{Arc, Mutex};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

use ::windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use ::windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2, UIA_CONTROLTYPE_ID, UIA_ListControlTypeId};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{HID_USAGE_GENERIC_MOUSE, HID_USAGE_PAGE_GENERIC};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::UI::Controls::LVM_GETSELECTEDCOUNT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetDoubleClickTime, VK_CONTROL, VK_SHIFT};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE,
    RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, DefWindowProcW, DispatchMessageW, FindWindowExW, GA_ROOT, GetAncestor, GetMessagePos, GetMessageTime,
    GetMessageW, GetSystemMetrics, IsWindowVisible, MSG, PostMessageW, SM_CXDOUBLECLK, SM_CXDRAG, SM_CYDOUBLECLK, SM_CYDRAG, SM_SWAPBUTTON,
    SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_CLOSE, WM_INPUT, WindowFromPoint,
};

use super::{Com, admin, wide, windows};
use crate::double_click::{self, Detector, Limits};
use crate::menu::Point;

const CLASS: &str = "kamoi.mouse";
/// How long Explorer has to say whether an icon was double-clicked.
const ANSWER_MS: u32 = 500;

/// What the thread and its owner tell each other. The registration is made and taken back only while this is locked.
#[derive(Default)]
struct Shared {
    /// The window that the mouse input goes to, once it is registered.
    window: Option<usize>,
    stopped: bool,
    /// The thread is giving up and watches no more.
    ended: bool,
}

/// The watching, which goes on for as long as the value lives.
pub struct Watcher {
    shared: Arc<Mutex<Shared>>,
    thread: JoinHandle<()>,
}

impl Watcher {
    /// Starts watching on a new thread; `None` if there is no thread to be had.
    pub fn start() -> Option<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let of_thread = shared.clone();
        let thread = Builder::new().spawn(move || watch(&of_thread)).ok()?;
        Some(Self { shared, thread })
    }

    /// Whether the thread has given up, as when the registration failed.
    pub fn has_ended(&self) -> bool {
        // (the thread runs on for a moment after it has recorded that; one that panicked has recorded nothing)
        self.thread.is_finished() || self.shared.lock().is_ok_and(|shared| shared.ended)
    }
}

impl Drop for Watcher {
    /// Takes the registration back and tells the thread to end, without waiting for it.
    fn drop(&mut self) {
        let Ok(mut shared) = self.shared.lock() else { return };
        shared.stopped = true;
        if let Some(window) = shared.window.take() {
            // (here and not on the thread: it must not come after the registration of a watcher started next)
            unregister();
            post_close(window as HWND);
        }
    }
}

/// What the thread does: watches until it is told to end or cannot go on.
fn watch(shared: &Arc<Mutex<Shared>>) {
    read_input(shared);
    if let Ok(mut shared) = shared.lock() {
        shared.ended = true;
        // (still registered: something other than the drop ended the loop, and no other watcher registers before that drop)
        if shared.window.take().is_some() {
            unregister();
        }
    }
}

/// Registers for the mouse input and reads it until the loop ends; returns at once if it cannot be registered.
fn read_input(shared: &Arc<Mutex<Shared>>) {
    let Ok(hwnd) = super::hidden_window(CLASS, None, wndproc) else { return };
    {
        let Ok(mut shared) = shared.lock() else { return };
        if shared.stopped || !register(hwnd) {
            return;
        }
        shared.window = Some(hwnd as usize);
    }
    let mut detector = Detector::default();
    message_loop(|msg| match msg.message {
        WM_INPUT => {
            if let Some(at) = read_report(&mut detector, msg.lParam) {
                let shared = shared.clone();
                let _ = Builder::new().spawn(move || open_if_empty(at, &shared));
            }
            true
        }
        WM_CLOSE => false,
        _ => true,
    });
}

/// Hands one report of the mouse to the detector. Returns where a double click asks for the menu.
fn read_report(detector: &mut Detector, input: LPARAM) -> Option<Point> {
    let flags = button_flags(input)?;
    let pressed = detector.is_pressed();
    // (moves alone come by the hundreds a second)
    if flags == 0 && !pressed {
        return None;
    }
    let at = message_position();
    let counts = || !is_down(VK_CONTROL) && !is_down(VK_SHIFT) && desktop_view_at(at).is_some();
    let limits = limits();
    let mut opened = None;
    for input in double_click::inputs(flags, metric(SM_SWAPBUTTON) != 0, pressed, at, message_time(), counts) {
        opened = detector.input(input, &limits).or(opened);
    }
    opened
}

/// Opens the desktop menu at `at` if there is empty space of the desktop there.
fn open_if_empty(at: Point, shared: &Mutex<Shared>) {
    if desktop_view_at(at).is_some_and(|view| is_empty_space(view, at))
        // (paused or turned off while Explorer was asked)
        && shared.lock().is_ok_and(|shared| !shared.stopped)
    {
        open_menu(at);
    }
}

/// Whether the double click at `at` on the desktop's view was on no icon. `false` if that cannot be told.
fn is_empty_space(view: HWND, at: Point) -> bool {
    let list = child_of_class(view, "SysListView32");
    // (hidden when the desktop is set to show no icons)
    if list.is_some_and(|list| !is_visible(list)) {
        return true;
    }
    // (into a process with greater rights, a message is dropped and answers 0 just as "nothing is selected" does, and UI
    // Automation cannot look)
    if !admin::is_elevated() && admin::has_full_token(list.unwrap_or(view)) != Some(false) {
        return false;
    }
    match list {
        Some(list) => selected_count(list) == Some(0),
        // (on its empty space the list itself is found: an icon, or a part of one such as its text, is something else)
        // (a window that came up there meanwhile, such as a folder the double click opened, has lists too)
        None => element_kind_at(at) == Some(UIA_ListControlTypeId) && desktop_view_at(at) == Some(view),
    }
}

fn open_menu(at: Point) {
    // (before the new process starts: while a menu is up its window cannot come to the front)
    super::dismiss_menus(std::ptr::null_mut());
    let (x, y) = (at.x.to_string(), at.y.to_string());
    if let Ok(menu) = super::spawn_self(&[crate::MENU_ARG, &x, &y]) {
        allow_foreground(menu.id());
    }
}

/// The view of Explorer's desktop, if the window at `at` is part of that desktop.
fn desktop_view_at(at: Point) -> Option<HWND> {
    let root = root_at(at);
    // (which of the two holds the view differs between versions of Windows and with what draws the wallpaper)
    if !windows::is_desktop(&windows::class_name(root)) {
        return None;
    }
    child_of_class(root, "SHELLDLL_DefView")
}

// ---- Windows -------------------------------------------------------------------------------------------------------

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // (a `WM_CLOSE` that is sent would have the window destroyed and the loop go on: posted, it ends the loop)
    if msg == WM_CLOSE {
        post_close(hwnd);
        return 0;
    }
    // (this is also the clean-up that `WM_INPUT` asks for)
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Runs the message loop of this thread until `each` says to end it.
fn message_loop(mut each: impl FnMut(&MSG) -> bool) {
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 && each(&msg) {
        unsafe { DispatchMessageW(&msg) };
    }
}

/// Asks for the input of the mice to come to the window, also while other windows are active.
fn register(hwnd: HWND) -> bool {
    register_mouse(RIDEV_INPUTSINK, hwnd)
}

fn unregister() {
    // (removing takes no window)
    register_mouse(RIDEV_REMOVE, std::ptr::null_mut());
}

fn register_mouse(flags: u32, hwnd: HWND) -> bool {
    let device = RAWINPUTDEVICE { usUsagePage: HID_USAGE_PAGE_GENERIC, usUsage: HID_USAGE_GENERIC_MOUSE, dwFlags: flags, hwndTarget: hwnd };
    unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

/// The `usButtonFlags` of the mouse input that a `WM_INPUT` carries in its `lParam`.
fn button_flags(input: LPARAM) -> Option<u16> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let header = size_of::<RAWINPUTHEADER>() as u32;
    let copied = unsafe { GetRawInputData(input as _, RID_INPUT, (&raw mut raw).cast(), &mut size, header) };
    if copied == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE {
        return None;
    }
    Some(unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags })
}

/// Where the pointer was at the message being dealt with.
fn message_position() -> Point {
    double_click::point_of(unsafe { GetMessagePos() })
}

fn message_time() -> u32 {
    unsafe { GetMessageTime() as u32 }
}

fn metric(index: i32) -> i32 {
    unsafe { GetSystemMetrics(index) }
}

fn limits() -> Limits {
    Limits {
        interval: unsafe { GetDoubleClickTime() },
        width: metric(SM_CXDOUBLECLK),
        height: metric(SM_CYDOUBLECLK),
        drag_x: metric(SM_CXDRAG),
        drag_y: metric(SM_CYDRAG),
    }
}

fn is_down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

/// The top-level window of what is at the point; null if nothing is.
fn root_at(at: Point) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(POINT { x: at.x, y: at.y }), GA_ROOT) }
}

/// The first child of the window with the class name. `parent` must not be null, which would search the top-level windows.
fn child_of_class(parent: HWND, class: &str) -> Option<HWND> {
    let child = unsafe { FindWindowExW(parent, std::ptr::null_mut(), wide(class).as_ptr(), std::ptr::null()) };
    (!child.is_null()).then_some(child)
}

fn is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) != 0 }
}

/// How many items of a list view are selected; `None` if it does not answer in time.
fn selected_count(list: HWND) -> Option<usize> {
    let mut count = 0;
    // (without SMTO_ERRORONEXIT a list that goes away meanwhile may answer 0, as if nothing were selected)
    let flags = SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
    let answered = unsafe { SendMessageTimeoutW(list, LVM_GETSELECTEDCOUNT, 0, 0, flags, ANSWER_MS, &mut count) };
    (answered != 0).then_some(count)
}

/// The control type of what UI Automation finds at the point. `None` if there is no answer in time.
fn element_kind_at(at: Point) -> Option<UIA_CONTROLTYPE_ID> {
    // (UI Automation is to be called from a thread with no windows, in the multithreaded apartment)
    let _com = Com::multithreaded();
    let automation: IUIAutomation2 = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.ok()?;
    unsafe { automation.SetConnectionTimeout(ANSWER_MS) }.ok()?;
    unsafe { automation.SetTransactionTimeout(ANSWER_MS) }.ok()?;
    let asked = Instant::now();
    let element = unsafe { automation.ElementFromPoint(::windows::Win32::Foundation::POINT { x: at.x, y: at.y }) }.ok()?;
    let kind = unsafe { element.CurrentControlType() }.ok()?;
    // (each wait has a time limit of its own, and they add up)
    (asked.elapsed() <= Duration::from_millis(ANSWER_MS.into())).then_some(kind)
}

/// Lets the process come to the front. Windows may refuse, and then there is nothing else to do.
fn allow_foreground(process: u32) {
    unsafe { AllowSetForegroundWindow(process) };
}

fn post_close(hwnd: HWND) {
    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
}
