//! The little window beside the cursor that shows a window's size while it is being resized.

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    DrawTextW, EndPaint, FW_SEMIBOLD, FillRect, GetDC, GetTextExtentPoint32W, HFONT, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MonitorFromPoint, PAINTSTRUCT, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HWND_TOPMOST,
    LWA_ALPHA, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, WM_ERASEBKGND, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::windows;
use super::{cursor, wide};

const CLASS: &str = "snapfade.sizetip";
const BACKGROUND: u32 = 0x0026_2320; // 0x00BBGGRR
const FOREGROUND: u32 = 0x00F5_F2F0;

pub struct SizeTip {
    hwnd: HWND,
    font: HFONT,
    dpi: u32,
    /// What is on the screen now.
    shown: Option<((i32, i32), (i32, i32))>,
    size: SIZE,
}

impl SizeTip {
    pub fn new() -> Self {
        let class = wide(CLASS);
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default() };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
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
            SetLayeredWindowAttributes(hwnd, 0, 240, LWA_ALPHA);
            let corners = DWMWCP_ROUNDSMALL;
            DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&raw const corners).cast(), 4);
            Self { hwnd, font: std::ptr::null_mut(), dpi: 0, shown: None, size: SIZE::default() }
        }
    }

    /// Shows `width` × `height` beside the cursor. Does nothing while neither has changed.
    pub fn show(&mut self, width: i32, height: i32) {
        let at = cursor();
        let now = ((width, height), (at.x, at.y));
        if self.shown == Some(now) {
            return;
        }
        let new_text = self.shown.is_none_or(|(size, _)| size != now.0);
        self.shown = Some(now);
        unsafe {
            let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
            let (mut dpi, mut _y) = (96, 96);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut _y);
            let new_font = dpi != self.dpi;
            if new_font {
                self.set_dpi(dpi);
            }
            if new_text || new_font {
                let text = wide(&format!("{width} × {height}"));
                self.size = self.measure(&text);
                SetWindowTextW(self.hwnd, text.as_ptr());
                InvalidateRect(self.hwnd, std::ptr::null(), 0);
            }
            let bounds = windows::monitor_info(monitor).map(|m| m.full).unwrap_or_default();
            let (x, y) = place((at.x, at.y), (self.size.cx, self.size.cy), bounds, self.px(18));
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, self.size.cx, self.size.cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    pub fn hide(&mut self) {
        if self.shown.take().is_some() {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    fn px(&self, at_96_dpi: i32) -> i32 {
        at_96_dpi * self.dpi as i32 / 96
    }

    unsafe fn set_dpi(&mut self, dpi: u32) {
        self.dpi = dpi;
        unsafe {
            let font = CreateFontW(
                -self.px(16),
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                0,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                wide("Segoe UI").as_ptr(),
            );
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, font as isize);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            self.font = font;
        }
    }

    unsafe fn measure(&self, text: &[u16]) -> SIZE {
        let mut size = SIZE::default();
        unsafe {
            let dc = GetDC(self.hwnd);
            let old = SelectObject(dc, self.font);
            GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32 - 1, &mut size);
            SelectObject(dc, old);
            ReleaseDC(self.hwnd, dc);
        }
        SIZE { cx: size.cx + self.px(20), cy: size.cy + self.px(10) }
    }
}

/// Below and right of the cursor, or on its other side where the display ends.
fn place(cursor: (i32, i32), size: (i32, i32), bounds: crate::geometry::Rect, gap: i32) -> (i32, i32) {
    let beside = |at: i32, len: i32, end: i32| if at + gap + len <= end { at + gap } else { at - gap - len };
    (beside(cursor.0, size.0, bounds.right), beside(cursor.1, size.1, bounds.bottom))
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut area = RECT::default();
            GetClientRect(hwnd, &mut area);
            let brush = CreateSolidBrush(BACKGROUND);
            FillRect(dc, &area, brush);
            DeleteObject(brush);
            let mut text = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
            let len = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32);
            let old = SelectObject(dc, GetWindowLongPtrW(hwnd, GWLP_USERDATA) as _);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, FOREGROUND);
            DrawTextW(dc, text.as_ptr(), len, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, old);
            EndPaint(hwnd, &ps);
            0
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}


#[cfg(test)]
mod tests {
    use super::place;
    use crate::geometry::Rect;

    #[test]
    fn the_tip_changes_side_at_the_end_of_the_display() {
        let screen = Rect::new(0, 0, 1000, 800);
        assert_eq!(place((100, 100), (80, 30), screen, 18), (118, 118));
        assert_eq!(place((990, 790), (80, 30), screen, 18), (892, 742));
    }
}
