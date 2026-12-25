//! The resident part: a hidden window that is told when a move or resize begins and ends, and when another window becomes
//! active.
//!
//! What keeps drags smooth: the notifications come out of context, so no code of ours is loaded into other programs and nothing
//! waits for us. There is no mouse or keyboard hook. During a drag all that happens is a timer in this process.

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART,
    GA_ROOT, GetAncestor, GetMessageW, IsWindow, IsZoomed, KillTimer, MSG, OBJID_WINDOW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetTimer, SetWindowPos,
    TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_ENDSESSION,
    WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_POPUP,
};

use super::dim::Dimmer;
use super::size_tip::SizeTip;
use super::{admin, autostart, tray, wide, windows};
use crate::config::{Config, SuspendKey};
use crate::geometry::{self, Gesture, Rect};

pub const CLASS: &str = "snapfade.engine";
/// The title of the engine's window when it has administrator rights.
pub const ELEVATED_TITLE: &str = "elevated";
/// The settings file has changed.
pub const WM_RELOAD: u32 = WM_APP + 1;
pub const WM_TRAY: u32 = WM_APP + 2;
/// A notification about another window: the event and the window.
const WM_EVENT: u32 = WM_APP + 3;

const TIMER_DRAG: usize = 1;
const TIMER_DROP: usize = 2;
const TIMER_FADE: usize = 3;
const TIMER_LOOK: usize = 4;

/// About the period of a 60 Hz display.
const FRAME_MS: u32 = 15;
/// How long after the end of a drag the window is looked at: Windows' own snapping may still be putting it in its place.
const DROP_DELAY_MS: u32 = 20;
/// Windows tells nobody when the active window goes to another display by Win+Shift+arrow, so it is looked up.
const LOOK_MS: u32 = 200;

struct Drag {
    hwnd: HWND,
    start: Rect,
    /// Windows restores a maximized window at the start of a drag; that change of size is no resize.
    gesture: Gesture,
    /// Whether the key that suspends snapping was down at the last look. The key is often let go together with the button.
    suspended: bool,
}

struct Engine {
    hwnd: HWND,
    config: Config,
    paused: bool,
    hooks: Vec<HWINEVENTHOOK>,
    drag: Option<Drag>,
    tip: SizeTip,
    dimmer: Dimmer,
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    /// The engine's window, for the one function that must not depend on whether the engine is borrowed.
    static WINDOW: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    /// Explorer sends it after it has restarted: its notification area is empty then.
    static TASKBAR_CREATED: u32 = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
}

fn with_engine<R>(f: impl FnOnce(&mut Engine) -> R) -> Option<R> {
    ENGINE.with(|e| e.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs until the user quits. Returns at once if the engine runs already.
pub fn run() -> Result<(), String> {
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, wide(r"Local\snapfade.engine").as_ptr());
        if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        // (the manifest says the same; this covers a build without one)
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let class = wide(CLASS);
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default() };
        RegisterClassW(&wc);
        Dimmer::register_class();
        let title = wide(if admin::is_elevated() { ELEVATED_TITLE } else { "" });
        // (a hidden top-level window, not a message-only one: those get no broadcasts such as WM_DISPLAYCHANGE)
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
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
        for message in [WM_RELOAD, WM_CLOSE, WM_TRAY, TASKBAR_CREATED.with(|m| *m)] {
            super::accept(hwnd, message);
        }
        WINDOW.set(hwnd);
        autostart::refresh();
        ENGINE.set(Some(Engine {
            hwnd,
            config: Config::default(),
            paused: false,
            hooks: Vec::new(),
            drag: None,
            tip: SizeTip::new(),
            dimmer: Dimmer::default(),
        }));
        tray::add(hwnd, false);
        with_engine(Engine::reload);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_EVENT => drop(with_engine(|e| e.on_event(wparam as u32, lparam as HWND))),
        WM_TIMER => drop(with_engine(|e| e.on_timer(wparam))),
        WM_RELOAD => drop(with_engine(Engine::reload)),
        WM_DISPLAYCHANGE => drop(with_engine(Engine::apply)),
        WM_TRAY => match lparam as u32 {
            WM_LBUTTONUP => open_settings(),
            WM_RBUTTONUP => {
                // (the menu runs a message loop of its own, so the engine must not be borrowed around it)
                let paused = with_engine(|e| e.paused).unwrap_or(false);
                match tray::menu(hwnd, paused) {
                    Some(tray::Command::Settings) => open_settings(),
                    Some(tray::Command::Pause) => drop(with_engine(Engine::toggle_pause)),
                    Some(tray::Command::Quit) => unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    },
                    None => {}
                }
            }
            _ => {}
        },
        WM_ENDSESSION if wparam != 0 => tray::remove(hwnd),
        WM_DESTROY => {
            tray::remove(hwnd);
            with_engine(Engine::stop);
            unsafe { PostQuitMessage(0) };
        }
        _ if msg == TASKBAR_CREATED.with(|m| *m) => tray::add(hwnd, with_engine(|e| e.paused).unwrap_or(false)),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    0
}

fn open_settings() {
    let _ = super::spawn_self(crate::SETTINGS_ARG);
}

/// Hands the notification on as a message, so that it is dealt with between two others and never in the middle of one.
unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, _child: i32, _thread: u32, _time: u32) {
    if object == OBJID_WINDOW && !hwnd.is_null() {
        unsafe { PostMessageW(WINDOW.get(), WM_EVENT, event as WPARAM, hwnd as LPARAM) };
    }
}

fn is_down(key: SuspendKey) -> bool {
    let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
    match key {
        SuspendKey::Shift => down(VK_SHIFT),
        SuspendKey::Ctrl => down(VK_CONTROL),
        SuspendKey::Alt => down(VK_MENU),
        SuspendKey::Win => down(VK_LWIN) || down(VK_RWIN),
        SuspendKey::None => false,
    }
}

impl Engine {
    fn reload(&mut self) {
        // (a file that cannot be read leaves the settings as they are; the settings window tells the user)
        if let Ok(config) = Config::load(&crate::config_path()) {
            self.config = config;
        }
        self.apply();
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        tray::update(self.hwnd, self.paused);
        self.apply();
    }

    /// Asks Windows for exactly what the settings need, and nothing while paused.
    fn apply(&mut self) {
        self.stop();
        if self.paused {
            self.dimmer.destroy();
            return;
        }
        if self.config.snap.enabled || self.config.size_tip.enabled {
            self.hook(EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND);
        }
        if self.config.dim.enabled {
            self.dimmer.enable(self.config.dim.darkness, self.config.dim.fade_ms);
        } else {
            self.dimmer.destroy();
        }
        if self.dimmer.has_shades() {
            self.hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND);
            self.set_timer(TIMER_LOOK, LOOK_MS);
            self.dimmer.look();
            self.fade();
        }
    }

    fn stop(&mut self) {
        for hook in self.hooks.drain(..) {
            unsafe { UnhookWinEvent(hook) };
        }
        for timer in [TIMER_DRAG, TIMER_DROP, TIMER_FADE, TIMER_LOOK] {
            self.kill_timer(timer);
        }
        self.drag = None;
        self.tip.hide();
    }

    fn hook(&mut self, first: u32, last: u32) {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let hook = unsafe { SetWinEventHook(first, last, std::ptr::null_mut(), Some(on_win_event), 0, 0, flags) };
        if !hook.is_null() {
            self.hooks.push(hook);
        }
    }

    fn set_timer(&self, id: usize, ms: u32) {
        unsafe { SetTimer(self.hwnd, id, ms, None) };
    }

    fn kill_timer(&self, id: usize) {
        unsafe { KillTimer(self.hwnd, id) };
    }

    fn on_event(&mut self, event: u32, hwnd: HWND) {
        match event {
            EVENT_SYSTEM_MOVESIZESTART => self.begin_drag(hwnd),
            EVENT_SYSTEM_MOVESIZEEND => self.end_drag(hwnd),
            EVENT_SYSTEM_FOREGROUND => self.look(),
            _ => {}
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_DRAG => self.follow_drag(),
            TIMER_DROP => {
                self.kill_timer(TIMER_DROP);
                if let Some(drag) = self.drag.take() {
                    self.snap(&drag);
                }
            }
            TIMER_FADE => self.fade(),
            TIMER_LOOK => self.look(),
            _ => {}
        }
    }

    fn look(&mut self) {
        if self.dimmer.look() {
            self.fade();
        }
    }

    fn fade(&mut self) {
        if self.dimmer.step() {
            self.set_timer(TIMER_FADE, FRAME_MS);
        } else {
            self.kill_timer(TIMER_FADE);
        }
    }

    fn begin_drag(&mut self, hwnd: HWND) {
        self.kill_timer(TIMER_DROP);
        self.drag = None;
        // (a window inside another one, as in old multi-document programs, is left alone)
        if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
            return;
        }
        if !self.config.exclude.is_empty() && windows::exe_of(hwnd).is_some_and(|exe| self.config.excludes(&exe)) {
            return;
        }
        let Some(start) = windows::visible_rect(hwnd) else { return };
        let gesture = if unsafe { IsZoomed(hwnd) } != 0 { Gesture::Move } else { Gesture::Undecided };
        let suspended = is_down(self.config.snap.suspend_key);
        self.drag = Some(Drag { hwnd, start, gesture, suspended });
        self.set_timer(TIMER_DRAG, FRAME_MS);
    }

    fn follow_drag(&mut self) {
        let Some(drag) = &mut self.drag else { return self.kill_timer(TIMER_DRAG) };
        let Some(now) = windows::visible_rect(drag.hwnd).filter(|_| unsafe { IsWindow(drag.hwnd) } != 0) else {
            // the program has ended in the middle of it
            self.drag = None;
            self.tip.hide();
            return self.kill_timer(TIMER_DRAG);
        };
        drag.gesture = drag.gesture.update(drag.start, now);
        drag.suspended = is_down(self.config.snap.suspend_key);
        if self.config.size_tip.enabled && matches!(drag.gesture, Gesture::Resize(_)) {
            self.tip.show(now.width(), now.height());
        }
    }

    fn end_drag(&mut self, hwnd: HWND) {
        self.kill_timer(TIMER_DRAG);
        self.tip.hide();
        match &mut self.drag {
            Some(drag) if drag.hwnd == hwnd && self.config.snap.enabled => {
                drag.suspended |= is_down(self.config.snap.suspend_key);
                if drag.suspended {
                    self.drag = None;
                } else {
                    self.set_timer(TIMER_DROP, DROP_DELAY_MS);
                }
            }
            _ => self.drag = None,
        }
    }

    fn snap(&self, drag: &Drag) {
        let hwnd = drag.hwnd;
        if windows::is_placed_by_windows(hwnd) {
            return;
        }
        let (Some(now), Some(outer)) = (windows::visible_rect(hwnd), windows::outer_rect(hwnd)) else { return };
        if now == drag.start {
            // clicked, or cancelled with Esc
            return;
        }
        let distance = self.config.snap.distance;
        let work_areas: Vec<Rect> = windows::monitors().iter().map(|m| m.work).collect();
        let targets = windows::snap_targets(hwnd);
        let goal = match drag.gesture.update(drag.start, now) {
            Gesture::Undecided => return,
            Gesture::Move => {
                let (dx, dy) = geometry::snap_move(now, &work_areas, &targets, distance);
                Rect::new(now.left + dx, now.top + dy, now.right + dx, now.bottom + dy)
            }
            Gesture::Resize(edges) if self.config.snap.on_resize => geometry::snap_resize(now, edges, &work_areas, &targets, distance),
            Gesture::Resize(_) => return,
        };
        if goal == now {
            return;
        }
        // (the window is placed by its outer rectangle; the invisible borders keep their width)
        let left = outer.left + goal.left - now.left;
        let top = outer.top + goal.top - now.top;
        let width = outer.width() + goal.width() - now.width();
        let height = outer.height() + goal.height() - now.height();
        // (ASYNC: a program that hangs takes the request when it wakes up, and we do not wait)
        let mut flags = SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
        if (width, height) == (outer.width(), outer.height()) {
            flags |= SWP_NOSIZE;
        }
        unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), left, top, width, height, flags) };
    }
}
