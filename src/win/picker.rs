//! Dragging the crosshair onto a window: the frame around the window under the cursor.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateSolidBrush, DeleteObject, RGN_DIFF, SetWindowRgn};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOT, GetAncestor, HWND_TOPMOST, IDC_CROSS, LWA_ALPHA, LoadCursorW, RegisterClassW,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WindowFromPoint,
};

use super::{cursor, wide, windows};
use crate::geometry::Rect;

const CLASS: &str = "snapfade.pickframe";
const COLOR: u32 = 0x0000_A5FF; // 0x00BBGGRR
const THICKNESS: i32 = 4;

/// Lives as long as the drag does.
pub struct Picker {
    frame: HWND,
    framed: Option<Rect>,
}

impl Picker {
    pub fn new() -> Self {
        let class = wide(CLASS);
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            // (registering it a second time fails and changes nothing)
            let wc = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: instance,
                hbrBackground: CreateSolidBrush(COLOR),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                DeleteObject(wc.hbrBackground);
            }
            let frame = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                std::ptr::null(),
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
            SetLayeredWindowAttributes(frame, 0, 255, LWA_ALPHA);
            Self { frame, framed: None }
        }
    }

    /// Frames the window under the cursor and gives its program. `None` over our own window.
    pub fn track(&mut self) -> Option<String> {
        // (egui sets the cursor only while it is over its own window)
        unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_CROSS)) };
        let target = unsafe { GetAncestor(WindowFromPoint(cursor()), GA_ROOT) };
        let target = (!target.is_null() && !windows::is_ours(target)).then_some(target);
        self.set_frame(target.and_then(windows::visible_rect));
        windows::exe_of(target?)
    }

    fn set_frame(&mut self, around: Option<Rect>) {
        if self.framed == around {
            return;
        }
        self.framed = around;
        unsafe {
            let Some(r) = around else {
                ShowWindow(self.frame, SW_HIDE);
                return;
            };
            let (w, h) = (r.width(), r.height());
            let ring = CreateRectRgn(0, 0, w, h);
            let hole = CreateRectRgn(THICKNESS, THICKNESS, w - THICKNESS, h - THICKNESS);
            CombineRgn(ring, ring, hole, RGN_DIFF);
            DeleteObject(hole);
            SetWindowRgn(self.frame, ring, 1); // (the window owns the region from here on)
            SetWindowPos(self.frame, HWND_TOPMOST, r.left, r.top, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.frame) };
    }
}
