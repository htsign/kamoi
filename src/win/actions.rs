//! Carries out what was chosen in the desktop menu.
//!
//! Folders and commands are started without administrator rights. The resident process, and with it the menu's, may have them:
//! Explorer is then asked to do the starting, and nothing is started if it cannot be asked.

use std::mem::size_of;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, IDispatch, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser, SVGIO_BACKGROUND,
    SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::core::{BSTR, Interface};
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};

use super::{Com, admin, from_wide, wide};
use crate::config::MenuItem;
use crate::launch::{self, Launch};
use crate::menu::Action;

pub fn perform(item: &MenuItem, action: Action) -> Result<(), String> {
    match (action, item) {
        (Action::Open, MenuItem::Settings { .. }) => open_settings(),
        (Action::Open, MenuItem::Folder { name, .. }) | (Action::Run, MenuItem::Command { name, .. }) => start(item, name),
        _ => Ok(()),
    }
}

fn open_settings() -> Result<(), String> {
    let settings = super::spawn_self(&[crate::SETTINGS_ARG])?;
    // (this process ends at once, and with it the reason Windows had to let the new one come to the front)
    unsafe { AllowSetForegroundWindow(settings.id()) };
    Ok(())
}

/// Opens a folder item or runs a command item.
fn start(item: &MenuItem, name: &str) -> Result<(), String> {
    let Some(launch) = launch::of(item, expand) else { return Ok(()) };
    let failed = |why: String| format!("「{name}」を開けませんでした。\n{why}");
    if let Some(why) = launch::unset(item, &launch) {
        return Err(failed(why.into()));
    }
    // (ShellExecuteEx may hand the call to shell extensions, which need COM)
    let _com = Com::new();
    // (what comes up may belong to another process than the one asked: Explorer, or a program that was running already)
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let started = if admin::may_be_elevated() { through_explorer(&launch) } else { directly(item, &launch) };
    started.map_err(|e| failed(format!("{}\n{e}", launch.file)))
}

/// `text` with its environment variables (`%NAME%`) replaced; unknown ones stay.
fn expand(text: &str) -> String {
    let source = wide(text);
    let length = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), std::ptr::null_mut(), 0) };
    let mut buf = vec![0; length as usize];
    let written = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), buf.as_mut_ptr(), length) };
    if written == 0 || written > length { text.into() } else { from_wide(&buf) }
}

/// Starts with the rights of this process. Why a folder did not open is returned; for a command, Windows itself does the telling.
fn directly(item: &MenuItem, launch: &Launch) -> Result<(), String> {
    let file = wide(&launch.file);
    let args = (!launch.args.is_empty()).then(|| wide(&launch.args));
    let dir = launch.dir.as_deref().map(wide);
    let folder = matches!(item, MenuItem::Folder { .. });
    // (a folder may be a `::{CLSID}`, which takes the item's own menu to open. A command goes without NO_UI: it can be of any kind,
    // and what Windows has to ask or to report about it is left to Windows)
    let mask = if folder { SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI } else { 0 };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // (NOASYNC: this process ends as soon as the call returns)
        fMask: mask | SEE_MASK_NOASYNC,
        lpFile: file.as_ptr(),
        lpParameters: args.as_ref().map_or(std::ptr::null(), |args| args.as_ptr()),
        lpDirectory: dir.as_ref().map_or(std::ptr::null(), |dir| dir.as_ptr()),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } != 0 || !folder {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    // (the user's own "no" to a UAC prompt of the program that opens folders)
    if error.raw_os_error() == Some(ERROR_CANCELLED as i32) { Ok(()) } else { Err(error.to_string()) }
}

/// Has Explorer start it, with the rights Explorer has. A failure to start past this point is not reported back.
fn through_explorer(launch: &Launch) -> Result<(), String> {
    let explain = |e: windows::core::Error| {
        format!("管理者権限にせずに開くための、エクスプローラーへの依頼に失敗しました。\n{} (0x{:08X})", e.message(), e.code().0)
    };
    let (shell, desktop) = explorer_shell().map_err(explain)?;
    // (what it starts gets its rights)
    match admin::has_full_token(desktop) {
        Some(false) => {}
        Some(true) => return Err("エクスプローラーが管理者権限で動いているため、管理者権限にせずに開くことができません。".into()),
        None => return Err("エクスプローラーの権限を確認できないため、開きませんでした。".into()),
    }
    let optional = |text: &str| if text.is_empty() { VARIANT::default() } else { VARIANT::from(BSTR::from(text)) };
    unsafe {
        shell.ShellExecute(
            &BSTR::from(launch.file.as_str()),
            &optional(&launch.args),
            &optional(launch.dir.as_deref().unwrap_or_default()),
            &VARIANT::default(),
            &VARIANT::from(SW_SHOWNORMAL),
        )
    }
    .map_err(explain)
}

/// The shell object that lives in the process of Explorer's desktop, and the desktop's window.
fn explorer_shell() -> windows::core::Result<(IShellDispatch2, HWND)> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let mut hwnd = 0;
        // (without a desktop this fails with a code that says success)
        let desktop = windows
            .FindWindowSW(&VARIANT::from(CSIDL_DESKTOP as i32), &VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
            .map_err(|e| {
                if e.code().is_ok() {
                    windows::core::Error::new(E_FAIL, "エクスプローラーのデスクトップが見つかりません。")
                } else {
                    e
                }
            })?;
        let browser: IShellBrowser = desktop.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
        let background: IDispatch = browser.QueryActiveShellView()?.GetItemObject(SVGIO_BACKGROUND)?;
        let shell = background.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
        Ok((shell, hwnd as isize as HWND))
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};

    use super::*;

    /// The Windows folder.
    fn windows_folder() -> String {
        std::env::var("SystemRoot").unwrap()
    }

    #[test]
    fn known_variables_are_replaced_and_unknown_ones_stay() {
        assert_eq!(expand(r"%SystemRoot%\%kamoi-unknown%"), format!(r"{}\%kamoi-unknown%", windows_folder()));
    }

    #[test]
    fn a_folder_that_does_not_exist_is_reported_as_not_found() {
        let _com = Com::new();
        let item = MenuItem::Folder { name: "f".into(), path: format!(r"{}\kamoi-no-such-folder", windows_folder()) };
        let launch = launch::of(&item, expand).unwrap();

        let why = directly(&item, &launch).unwrap_err();

        // (Windows documents both, and not which of them a missing folder gets)
        let not_found = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].map(|code| std::io::Error::from_raw_os_error(code as i32).to_string());
        assert!(not_found.contains(&why), "{why}");
    }
}
