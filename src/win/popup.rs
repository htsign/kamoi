//! The desktop menu drawn with the Windows standard menu.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, EndMenu, GetSystemMetrics, HMENU, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, RegisterClassW, SM_MENUDROPALIGNMENT, SetForegroundWindow, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_CLOSE, WM_INITMENUPOPUP, WNDCLASSW, WS_POPUP,
};

use super::wide;
use crate::menu::{Choice, Content, Item, Point, Renderer};
use crate::standard_menu::{self, Commands, Entry};

/// The class of the window that owns an open menu, by which `--quit` finds it.
pub const CLASS: &str = "kamoi.menu";

static CLOSE_ENDS_PROCESS: AtomicBool = AtomicBool::new(false);

/// From here on, asking the menu's window to close ends this process. For once what was chosen has been carried out: `--quit` would
/// otherwise wait in vain while a message of failure is up.
pub fn end_process_on_close() {
    CLOSE_ENDS_PROCESS.store(true, Ordering::Relaxed);
}

/// What the window needs while the menu is open.
struct Session {
    content: Rc<RefCell<dyn Content>>,
    commands: Commands,
    /// The submenus not yet opened, and the items they belong to.
    unfilled: Vec<(HMENU, Item)>,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

pub struct StandardMenu;

impl Renderer for StandardMenu {
    fn show(&mut self, content: Rc<RefCell<dyn Content>>, at: Point) -> Result<Option<Choice>, String> {
        unsafe {
            // (the manifest says the same; this covers a build without one)
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let hwnd = owner_window()?;
            let popup = CreatePopupMenu();
            if popup.is_null() {
                let error = std::io::Error::last_os_error().to_string();
                DestroyWindow(hwnd);
                return Err(error);
            }
            let mut session = Session { content, commands: Commands::default(), unfilled: Vec::new() };
            session.fill(popup, None);
            SESSION.set(Some(session));

            // (without coming to the front, the menu does not close when the user clicks elsewhere)
            SetForegroundWindow(hwnd);
            let align = if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 { TPM_RIGHTALIGN } else { TPM_LEFTALIGN };
            // (without TPM_NONOTIFY: the window has to hear of the submenus about to open)
            let chosen = TrackPopupMenuEx(popup, TPM_RETURNCMD | TPM_RIGHTBUTTON | align, at.x, at.y, hwnd, std::ptr::null());

            let choice = SESSION.take().and_then(|session| session.commands.choice(chosen));
            DestroyMenu(popup);
            // (the window is left to the end of the process: `--quit` waits for it, also while the choice is carried out)
            Ok(choice)
        }
    }
}

/// A hidden window for the menu to send its messages to.
fn owner_window() -> Result<HWND, String> {
    unsafe {
        let class = wide(CLASS);
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default() };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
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
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        // (for `--quit` without administrator rights while this process has them)
        super::accept(hwnd, WM_CLOSE);
        Ok(hwnd)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INITMENUPOPUP => SESSION.with(|session| {
            if let Ok(mut session) = session.try_borrow_mut()
                && let Some(session) = session.as_mut()
            {
                session.open(wparam as HMENU);
            }
        }),
        // (the window stays until the process ends)
        WM_CLOSE => {
            if CLOSE_ENDS_PROCESS.load(Ordering::Relaxed) {
                std::process::exit(0);
            }
            unsafe { EndMenu() };
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    0
}

impl Session {
    /// Fills a submenu the first time it opens.
    fn open(&mut self, popup: HMENU) {
        if let Some(at) = self.unfilled.iter().position(|(unfilled, _)| *unfilled == popup) {
            let (_, item) = self.unfilled.swap_remove(at);
            self.fill(popup, Some(&item));
        }
    }

    fn fill(&mut self, popup: HMENU, parent: Option<&Item>) {
        let items = self.content.borrow_mut().children(parent.map(|item| item.id));
        for entry in standard_menu::entries(parent, items) {
            let append = |flags, id: usize, label: &str| unsafe { AppendMenuW(popup, flags, id, wide(label).as_ptr()) };
            match entry {
                Entry::Separator => unsafe {
                    AppendMenuW(popup, MF_SEPARATOR, 0, std::ptr::null());
                },
                Entry::Choosable { label, choice } => {
                    append(MF_STRING, self.commands.add(choice), &label);
                }
                Entry::Submenu { label, of } => {
                    let submenu = unsafe { CreatePopupMenu() };
                    // (once appended it is destroyed along with the menu it is in)
                    if !submenu.is_null() && append(MF_STRING | MF_POPUP, submenu as usize, &label) != 0 {
                        self.unfilled.push((submenu, of));
                    } else if !submenu.is_null() {
                        unsafe { DestroyMenu(submenu) };
                    }
                }
                Entry::Unavailable { label } => {
                    append(MF_STRING | MF_GRAYED, 0, &label);
                }
            }
        }
    }
}
