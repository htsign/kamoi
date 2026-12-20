//! Start at sign-in, through the user's own `Run` key.

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};

use super::{from_wide, wide};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "snapfade";

fn command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(format!("\"{}\" {}", exe.display(), crate::BACKGROUND_ARG))
}

fn registered() -> Option<String> {
    let mut buf = vec![0u16; 4096];
    let mut bytes = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(KEY).as_ptr(),
            wide(VALUE).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (r == ERROR_SUCCESS).then(|| from_wide(&buf))
}

pub fn is_on() -> bool {
    registered().is_some()
}

pub fn set(on: bool) -> Result<(), String> {
    let (key, value) = (wide(KEY), wide(VALUE));
    let r = if on {
        let command = wide(&command()?);
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), REG_SZ, command.as_ptr().cast(), (command.len() * 2) as u32)
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) }
    };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(std::io::Error::from_raw_os_error(r as i32).to_string()) }
}

/// Points an existing entry at this copy of the program, which may have been moved or updated since.
pub fn refresh() {
    if let (Some(old), Ok(new)) = (registered(), command())
        && old != new
    {
        let _ = set(true);
    }
}
