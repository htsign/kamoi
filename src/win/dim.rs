//! The shade over the displays that are not in use: one black, see-through, click-through window per display.

use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    BLACK_BRUSH, GetStockObject, HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, HWND_TOPMOST, LWA_ALPHA, RegisterClassW, SW_HIDE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetPropW, SetWindowPos, ShowWindow, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::windows::{self, Monitor};
use super::{cursor, wide};

const CLASS: &str = "snapfade.shade";

struct Shade {
    hwnd: HWND,
    monitor: Monitor,
    /// 0 to 255, in steps finer than the window's alpha.
    alpha: f32,
    goal: f32,
}

#[derive(Default)]
pub struct Dimmer {
    shades: Vec<Shade>,
    active: Option<HMONITOR>,
    /// The alpha of a shaded display, and how fast it is reached (per millisecond; infinite: at once).
    dark: f32,
    speed: f32,
    last_step: Option<Instant>,
}

impl Dimmer {
    pub fn register_class() {
        let class = wide(CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
            hbrBackground: unsafe { GetStockObject(BLACK_BRUSH) },
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        unsafe { RegisterClassW(&wc) };
    }

    /// Makes the shades fit the displays there are now. With a single display there is nothing to shade.
    pub fn enable(&mut self, darkness_percent: u8, fade_ms: u32) {
        self.dark = f32::from(darkness_percent) * 255.0 / 100.0;
        self.speed = if fade_ms == 0 { f32::INFINITY } else { self.dark / fade_ms as f32 };
        let monitors = windows::monitors();
        let monitors = if monitors.len() > 1 { monitors } else { Vec::new() };
        if monitors != self.shades.iter().map(|s| s.monitor).collect::<Vec<_>>() {
            self.destroy();
            self.shades = monitors.into_iter().filter_map(Shade::new).collect();
        }
        self.set_goals();
    }

    pub fn destroy(&mut self) {
        for shade in self.shades.drain(..) {
            unsafe { DestroyWindow(shade.hwnd) };
        }
        self.active = None;
    }

    /// Whether there is anything to watch for.
    pub fn has_shades(&self) -> bool {
        !self.shades.is_empty()
    }

    /// Finds the display in use. Tells whether it has changed.
    pub fn look(&mut self) -> bool {
        match active_monitor() {
            Some(m) if self.active != Some(m) => {
                self.active = Some(m);
                self.set_goals();
                true
            }
            _ => false,
        }
    }

    fn set_goals(&mut self) {
        for s in &mut self.shades {
            // (before the first look nothing is shaded, rather than everything)
            s.goal = if self.active.is_none_or(|a| a == s.monitor.handle) { 0.0 } else { self.dark };
        }
        self.last_step = Some(Instant::now());
    }

    /// One step of the fade. Tells whether more are to come.
    pub fn step(&mut self) -> bool {
        let now = Instant::now();
        let ms = self.last_step.replace(now).map_or(0.0, |t| (now - t).as_secs_f32() * 1000.0);
        // (zero times infinity is no number: a first step right after the goal was set)
        let most = if self.speed.is_finite() { self.speed * ms } else { 255.0 };
        let mut more = false;
        for s in &mut self.shades {
            if s.alpha != s.goal {
                s.set(s.alpha + (s.goal - s.alpha).clamp(-most, most));
                more |= s.alpha != s.goal;
            }
        }
        more
    }
}

impl Shade {
    fn new(monitor: Monitor) -> Option<Self> {
        let r = monitor.full;
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                wide(CLASS).as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                r.left,
                r.top,
                r.width(),
                r.height(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            // Without it the shell may take a window of the display's size for a full-screen program and put the taskbar
            // behind the others (documented at ITaskbarList2::MarkFullscreenWindow).
            SetPropW(hwnd, wide("NonRudeHWND").as_ptr(), 1 as _);
            Some(Self { hwnd, monitor, alpha: 0.0, goal: 0.0 })
        }
    }

    fn set(&mut self, alpha: f32) {
        let was_hidden = self.alpha == 0.0;
        self.alpha = alpha;
        unsafe {
            SetLayeredWindowAttributes(self.hwnd, 0, alpha.round() as u8, LWA_ALPHA);
            if alpha == 0.0 {
                // (a hidden window costs the compositor nothing)
                ShowWindow(self.hwnd, SW_HIDE);
            } else if was_hidden {
                SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            }
        }
    }
}

/// The display of the active window. The desktop is one window across all displays, so there the cursor decides.
fn active_monitor() -> Option<HMONITOR> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() || windows::is_ours(hwnd) {
        return None;
    }
    let monitor = unsafe {
        if windows::is_desktop(&windows::class_name(hwnd)) {
            MonitorFromPoint(cursor(), MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        }
    };
    (!monitor.is_null()).then_some(monitor)
}
