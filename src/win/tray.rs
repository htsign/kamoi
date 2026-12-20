//! The icon in the notification area and its menu.

use std::mem::size_of;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_CHECKED, MF_SEPARATOR,
    MF_STRING, PostMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, SetMenuDefaultItem, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};

use super::{cursor, engine, wide};

const ICON_RESOURCE: usize = 1;

#[derive(Clone, Copy, PartialEq)]
pub enum Command {
    Settings = 1,
    Pause = 2,
    Quit = 3,
}

fn data(hwnd: HWND, paused: bool) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: engine::WM_TRAY,
        hIcon: icon(),
        ..Default::default()
    };
    let tip = wide(if paused { "snapfade（一時停止中）" } else { "snapfade" });
    d.szTip[..tip.len()].copy_from_slice(&tip);
    d
}

fn icon() -> HICON {
    unsafe {
        LoadImageW(
            GetModuleHandleW(std::ptr::null()),
            ICON_RESOURCE as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
    }
}

pub fn add(hwnd: HWND, paused: bool) {
    unsafe { Shell_NotifyIconW(NIM_ADD, &data(hwnd, paused)) };
}

pub fn update(hwnd: HWND, paused: bool) {
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data(hwnd, paused)) };
}

pub fn remove(hwnd: HWND) {
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data(hwnd, false)) };
}

/// Shows the menu at the cursor and waits for the choice.
pub fn menu(hwnd: HWND, paused: bool) -> Option<Command> {
    unsafe {
        let menu = CreatePopupMenu();
        let item = |flags, command: Command, text: &str| AppendMenuW(menu, MF_STRING | flags, command as usize, wide(text).as_ptr());
        item(0, Command::Settings, "設定(&S)…");
        item(if paused { MF_CHECKED } else { 0 }, Command::Pause, "一時停止(&P)");
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        item(0, Command::Quit, "終了(&X)");
        SetMenuDefaultItem(menu, Command::Settings as u32, 0);
        // (both calls around it are what makes a notification area menu close when the user clicks elsewhere)
        SetForegroundWindow(hwnd);
        let at = cursor();
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, hwnd, std::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        [Command::Settings, Command::Pause, Command::Quit].into_iter().find(|&c| c as i32 == chosen)
    }
}
