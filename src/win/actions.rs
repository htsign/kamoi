//! Carries out what was chosen in the desktop menu.

use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::config::MenuItem;
use crate::menu::Action;

pub fn perform(item: &MenuItem, action: Action) -> Result<(), String> {
    match (action, item) {
        (Action::Open, MenuItem::Settings { .. }) => open_settings(),
        (Action::Open, MenuItem::Folder { .. }) => Ok(()),
        (Action::Run, MenuItem::Command { .. }) => Ok(()),
        _ => Ok(()),
    }
}

fn open_settings() -> Result<(), String> {
    let settings = super::spawn_self(crate::SETTINGS_ARG)?;
    // (this process ends at once, and with it the reason Windows had to let the new one come to the front)
    unsafe { AllowSetForegroundWindow(settings.id()) };
    Ok(())
}
