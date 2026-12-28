//! The desktop menu drawn with the Windows standard menu.

use std::cell::RefCell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DefWindowProcW, DestroyMenu, EndMenu, GetSystemMetrics, HMENU, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, SM_MENUDROPALIGNMENT, SetForegroundWindow, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    WM_APP, WM_CLOSE, WM_INITMENUPOPUP,
};

use super::wide;
use crate::menu::{Choice, Content, Item, Point, Renderer};
use crate::standard_menu::{self, Commands, Entry};

/// The class of the window that owns an open menu, by which `--quit` and the other menus find it.
pub const CLASS: &str = "kamoi.menu";
/// Closes the menu. Unlike `WM_CLOSE` it never ends the process, which may have a message of failure up.
pub const WM_DISMISS: u32 = WM_APP + 1;
/// How long a process waits for its turn to make a menu's window. One that does not get it in this time goes on without, as the
/// holder is stuck.
const TURN_MS: u32 = 1000;
/// How long the menu's window tries to come to the front, which Windows refuses while a menu just dismissed is still up. Where the
/// process has no right to the front at all, every menu shows this much later.
const FRONT_MS: u64 = 200;
/// How long it waits between two tries.
const FRONT_RETRY_MS: u64 = 10;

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
            let popup = CreatePopupMenu();
            if popup.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut session = Session { content, commands: Commands::default(), unfilled: Vec::new() };
            session.fill(popup, None);
            // (only once the menu is filled, so that little time passes between making the window and bringing it to the front)
            let hwnd = match owner_window() {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    DestroyMenu(popup);
                    return Err(error);
                }
            };
            SESSION.set(Some(session));

            // (without coming to the front, the menu does not close when the user clicks elsewhere)
            bring_to_front(hwnd);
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

/// The turn to make a menu's window, which the menu processes take one at a time while the value lives.
struct Turn(Option<OwnedHandle>);

impl Turn {
    fn take() -> Self {
        let mutex = unsafe {
            let mutex = CreateMutexW(std::ptr::null(), 0, wide(r"Local\kamoi.menu").as_ptr());
            (!mutex.is_null()).then(|| OwnedHandle::from_raw_handle(mutex))
        };
        if let Some(mutex) = &mutex {
            unsafe { WaitForSingleObject(mutex.as_raw_handle(), TURN_MS) };
        }
        Turn(mutex)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(mutex) = &self.0 {
            unsafe { ReleaseMutex(mutex.as_raw_handle()) };
        }
    }
}

/// A hidden window for the menu to send its messages to. Closes the menus that other processes have a window for by then, so
/// that of menus started close together only one stays.
fn owner_window() -> Result<HWND, String> {
    // (in turns: two that looked for each other's window at the same time would both close)
    let _turn = Turn::take();
    let hwnd = super::hidden_window(CLASS, None, wndproc)?;
    // (for `--quit` without administrator rights while this process has them)
    super::accept(hwnd, WM_CLOSE);
    super::accept(hwnd, WM_DISMISS);
    super::dismiss_menus(hwnd);
    Ok(hwnd)
}

/// Brings the window to the front, trying again for a while if Windows refuses.
fn bring_to_front(hwnd: HWND) {
    let deadline = Instant::now() + Duration::from_millis(FRONT_MS);
    while unsafe { SetForegroundWindow(hwnd) } == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(FRONT_RETRY_MS));
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INITMENUPOPUP => SESSION.with(|session| {
            if let Ok(mut session) = session.try_borrow_mut()
                && let Some(session) = session.as_mut()
            {
                session.open(wparam as HMENU);
            }
        }),
        WM_DISMISS => {
            unsafe { EndMenu() };
        }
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
