//! Running the resident process as administrator, always: a task in the Task Scheduler that starts it with the user's full
//! rights and without a UAC prompt. A service would not do: it lives in session 0, out of reach of the user's windows.
//!
//! The task exists exactly while the option is on; there is no second record of it in the settings. It has no trigger: however
//! kamoi is started (by hand, at sign-in through the `Run` key), a start without administrator rights hands over to the task.
//!
//! Adding and removing the task needs administrator rights. Both are done by this program started once more through UAC
//! (`--admin-on`, `--admin-off`), which also restarts the resident process, so one prompt is enough.

use std::marker::PhantomData;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::TaskScheduler::{
    IExecAction, IRegisteredTask, ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, HRESULT, Interface};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE, HWND, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_DEBUG_NAME, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_ELEVATION_TYPE, TOKEN_INFORMATION_CLASS, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
    TokenElevation, TokenElevationType, TokenElevationTypeFull, TokenUser,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::{Com, open_process, owner_of, wide};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Off,
    On,
    /// There is a task, but it does not start this copy of kamoi, which was moved or updated since. Holds the path that it
    /// starts, or nothing if that cannot be read.
    Elsewhere(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Error {
    /// The user said no to the UAC prompt.
    Cancelled,
    /// UAC took the password of another account, so this one is no administrator's.
    NotAnAdministrator,
    /// The task is as asked, but the resident process has not come up.
    NotStarted,
    Windows(HRESULT),
}

// How `Error` crosses from the elevated process to the one that asked, beside HRESULTs (which have the top bit set).
const EXIT_NOT_AN_ADMINISTRATOR: u32 = 0x2000_0001;
const EXIT_NOT_STARTED: u32 = 0x2000_0002;

impl Error {
    fn exit_code(self) -> u32 {
        match self {
            Error::Cancelled => ERROR_CANCELLED,
            Error::NotAnAdministrator => EXIT_NOT_AN_ADMINISTRATOR,
            Error::NotStarted => EXIT_NOT_STARTED,
            Error::Windows(hr) => hr.0 as u32,
        }
    }

    fn from_exit_code(code: u32) -> Result<(), Self> {
        Err(match code {
            0 => return Ok(()),
            ERROR_CANCELLED => Error::Cancelled,
            EXIT_NOT_AN_ADMINISTRATOR => Error::NotAnAdministrator,
            EXIT_NOT_STARTED => Error::NotStarted,
            code => Error::Windows(HRESULT(code as i32)),
        })
    }

    /// What to tell the user; nothing after their own "no".
    pub fn message(self) -> Option<String> {
        match self {
            Error::Cancelled => None,
            Error::NotAnAdministrator => Some("サインイン中のアカウントが管理者ではないため、この機能は使えません。".into()),
            Error::NotStarted => Some("設定は切り替わりましたが、常駐プロセスの起動を確認できませんでした。".into()),
            Error::Windows(hr) => Some(format!("管理者権限の設定を変更できませんでした。\n{} (0x{:08X})", hr.message(), hr.0)),
        }
    }
}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Error::Windows(e.code())
    }
}

// ---- This process and its user -------------------------------------------------------------------------------------

fn with_token<R>(process: HANDLE, f: impl FnOnce(HANDLE) -> Option<R>) -> Option<R> {
    let mut token = std::ptr::null_mut();
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let r = f(token);
        CloseHandle(token);
        r
    }
}

/// One of the fixed-size facts about a token; `T` is the type that goes with `class`.
fn token_value<T: Default>(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Option<T> {
    let mut value = T::default();
    let mut len = 0;
    let ok = unsafe { GetTokenInformation(token, class, (&raw mut value).cast(), size_of::<T>() as u32, &mut len) };
    (ok != 0).then_some(value)
}

fn elevation() -> Option<bool> {
    with_token(unsafe { GetCurrentProcess() }, |token| token_value::<TOKEN_ELEVATION>(token, TokenElevation))
        .map(|e| e.TokenIsElevated != 0)
}

/// Whether this process has administrator rights.
pub fn is_elevated() -> bool {
    elevation().unwrap_or(false)
}

/// [`is_elevated`] for where it does harm to take a process with the rights for one without: `true` if it cannot be told.
pub fn may_be_elevated() -> bool {
    elevation().unwrap_or(true)
}

/// The privilege to look into the processes of other accounts (`SeDebugPrivilege`), switched on for as long as the value lives. It
/// stays off if this process does not hold it.
struct DebugPrivilege {
    token: OwnedHandle,
    /// What to put back; nothing if nothing was changed.
    before: TOKEN_PRIVILEGES,
}

impl DebugPrivilege {
    fn enable() -> Option<Self> {
        let mut token = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut wanted = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES { Attributes: SE_PRIVILEGE_ENABLED, ..Default::default() }],
        };
        if unsafe { LookupPrivilegeValueW(std::ptr::null(), SE_DEBUG_NAME, &mut wanted.Privileges[0].Luid) } == 0 {
            return None;
        }
        let mut before = TOKEN_PRIVILEGES::default();
        let mut len = 0;
        let size = size_of::<TOKEN_PRIVILEGES>() as u32;
        let ok = unsafe { AdjustTokenPrivileges(token.as_raw_handle(), 0, &wanted, size, &mut before, &mut len) };
        (ok != 0).then_some(Self { token, before })
    }
}

impl Drop for DebugPrivilege {
    fn drop(&mut self) {
        unsafe { AdjustTokenPrivileges(self.token.as_raw_handle(), 0, &self.before, 0, std::ptr::null_mut(), std::ptr::null_mut()) };
    }
}

/// Whether the process of a window runs with the full one of the two sets of rights that UAC gives an administrator; `None` if that
/// cannot be told. With UAC off, and for the built-in Administrator, there is no pair of sets, and this is `false`.
pub fn has_full_token(hwnd: HWND) -> Option<bool> {
    let (_, id) = owner_of(hwnd)?;
    let kind = || {
        let process = open_process(id, PROCESS_QUERY_LIMITED_INFORMATION)?;
        with_token(process.as_raw_handle(), |token| token_value::<TOKEN_ELEVATION_TYPE>(token, TokenElevationType))
    };
    // (the privilege is switched on only if needed, for a window of another account: a standard user can elevate kamoi with the
    // password of an administrator)
    kind()
        .or_else(|| {
            let _privilege = DebugPrivilege::enable();
            kind()
        })
        .map(|kind| kind == TokenElevationTypeFull)
}

/// The user's SID as text.
fn user_sid() -> Option<String> {
    with_token(unsafe { GetCurrentProcess() }, |token| unsafe {
        let mut len = 0;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        // (u64: the structure at its start holds a pointer)
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
            return None;
        }
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut text = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return None;
        }
        let sid = windows::core::PWSTR(text).to_string().ok();
        LocalFree(text.cast());
        sid
    })
}

fn last_error() -> Error {
    Error::Windows(HRESULT::from_win32(unsafe { GetLastError() }))
}

// ---- The task ------------------------------------------------------------------------------------------------------

/// The connection to the Task Scheduler. COM stays up as long as it does.
struct Scheduler {
    root: ITaskFolder,
    task_name: BSTR,
    sid: String,
    _com: Com,
}

impl Scheduler {
    fn connect() -> Result<Self, Error> {
        let sid = user_sid().ok_or_else(last_error)?;
        let com = Com::new();
        let none = VARIANT::default();
        let root = unsafe {
            let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            service.Connect(&none, &none, &none, &none)?;
            service.GetFolder(&BSTR::from("\\"))?
        };
        // (all users of the computer share the folder)
        Ok(Self { root, task_name: BSTR::from(format!("kamoi-{sid}")), sid, _com: com })
    }

    fn find(&self) -> Result<Option<Task<'_>>, Error> {
        match unsafe { self.root.GetTask(&self.task_name) } {
            Ok(task) => Ok(Some(Task { task, _scheduler: PhantomData })),
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn register(&self, highest: bool) -> Result<Task<'_>, Error> {
        let exe = std::env::current_exe().map_err(|e| Error::Windows(HRESULT::from_win32(e.raw_os_error().unwrap_or(0) as u32)))?;
        let xml = task_xml(&exe.display().to_string(), crate::TASK_ARG, &self.sid, highest);
        let none = VARIANT::default();
        let task = unsafe {
            self.root.RegisterTask(
                &self.task_name,
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &none,
                &none,
                TASK_LOGON_INTERACTIVE_TOKEN,
                &none,
            )?
        };
        Ok(Task { task, _scheduler: PhantomData })
    }

    fn delete(&self) -> Result<(), Error> {
        match unsafe { self.root.DeleteTask(&self.task_name, 0) } {
            Err(e) if e.code() != ERROR_FILE_NOT_FOUND.to_hresult() => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// A registered task. It borrows the scheduler because the end of COM takes the code behind the task with it.
struct Task<'a> {
    task: IRegisteredTask,
    _scheduler: PhantomData<&'a Scheduler>,
}

impl Task<'_> {
    /// The program that it starts.
    fn command(&self) -> windows::core::Result<String> {
        let mut path = BSTR::new();
        unsafe { self.task.Definition()?.Actions()?.get_Item(1)?.cast::<IExecAction>()?.Path(&mut path)? };
        Ok(path.to_string())
    }

    fn state(&self) -> State {
        // (a task that cannot be read is still there, and the user must be able to switch it off)
        let Some(path) = self.command().ok().filter(|p| !p.is_empty()) else { return State::Elsewhere(None) };
        let ours = std::env::current_exe().unwrap_or_default().display().to_string();
        if path.to_lowercase() == ours.to_lowercase() { State::On } else { State::Elsewhere(Some(path)) }
    }

    fn run(&self) -> windows::core::Result<()> {
        unsafe { self.task.Run(&VARIANT::default()) }.map(drop)
    }
}

/// The task's definition.
///
/// Left out, these would get in the way: the default priority (7) puts the process below normal ones and slows its memory and
/// disk access, the default time limit ends it after three days, and on battery power it would not start or would be stopped.
fn task_xml(exe: &str, argument: &str, sid: &str, highest: bool) -> String {
    let exe = escape(exe);
    let run_level = if highest { "HighestAvailable" } else { "LeastPrivilege" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>kamoi を管理者権限で起動します。kamoi の設定でオフにすると削除されます。</Description>
  </RegistrationInfo>
  <Triggers/>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>{run_level}</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{argument}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

// ---- What the rest of the program uses -----------------------------------------------------------------------------

pub fn state() -> Result<State, Error> {
    let scheduler = Scheduler::connect()?;
    Ok(scheduler.find()?.map_or(State::Off, |task| task.state()))
}

/// Hands a start without administrator rights over to the task. `false` if there is no task of this copy, or it does not bring
/// the resident process up: the caller then goes on with the rights it has.
pub fn hand_over() -> bool {
    let run = || -> Result<bool, Error> {
        if is_elevated() {
            return Ok(false);
        }
        let scheduler = Scheduler::connect()?;
        let Some(task) = scheduler.find()?.filter(|t| t.state() == State::On) else { return Ok(false) };
        task.run()?;
        Ok(wait_for_engine())
    };
    super::engine_runs() || run().unwrap_or(false)
}

/// Adds or removes the task and restarts the resident process accordingly. Shows the UAC prompt if it has to, and waits: not for
/// the interface thread.
pub fn set(on: bool) -> Result<(), Error> {
    let sid = user_sid().ok_or_else(last_error)?;
    if is_elevated() {
        return set_elevated(on, &sid);
    }
    let exe = std::env::current_exe().unwrap_or_default().display().to_string();
    let (exe, verb) = (wide(&exe), wide("runas"));
    let arguments = wide(&format!("{} {sid}", if on { crate::ADMIN_ON_ARG } else { crate::ADMIN_OFF_ARG }));
    // (ShellExecuteEx may hand the call to shell extensions, which need COM)
    let _com = Com::new();
    unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            hwnd: super::settings_window().unwrap_or(std::ptr::null_mut()),
            lpVerb: verb.as_ptr(),
            lpFile: exe.as_ptr(),
            lpParameters: arguments.as_ptr(),
            nShow: SW_HIDE,
            ..Default::default()
        };
        if ShellExecuteExW(&mut info) == 0 {
            return Err(if GetLastError() == ERROR_CANCELLED { Error::Cancelled } else { last_error() });
        }
        let mut code = 0;
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Error::from_exit_code(code)
    }
}

/// The elevated process that [`set`] starts. Its exit code carries the outcome.
pub fn main(on: bool, for_sid: &str) -> ! {
    std::process::exit(set_elevated(on, for_sid).map_or_else(|e| e.exit_code() as i32, |()| 0))
}

fn set_elevated(on: bool, for_sid: &str) -> Result<(), Error> {
    let scheduler = Scheduler::connect()?;
    if scheduler.sid != for_sid {
        return Err(Error::NotAnAdministrator);
    }
    // (registered before anything is stopped: if it fails, all stays as it was)
    let task = scheduler.register(on)?;
    let _ = super::close(super::engine_window);
    let started = task.run().is_ok() && wait_for_engine();
    if !on {
        // The same task, without the rights, has just been used to start the resident process: a child of this process would have
        // inherited them. Deleting a task leaves the program that it has started alone.
        scheduler.delete()?;
    }
    if started { Ok(()) } else { Err(Error::NotStarted) }
}

fn wait_for_engine() -> bool {
    (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        super::engine_runs()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_survive_the_way_through_an_exit_code() {
        let access_denied = Error::Windows(HRESULT(0x8007_0005_u32 as i32));
        for e in [Error::Cancelled, Error::NotAnAdministrator, Error::NotStarted, access_denied] {
            assert_eq!(Error::from_exit_code(e.exit_code()), Err(e));
        }
        assert_eq!(Error::from_exit_code(0), Ok(()));
    }

    #[test]
    fn the_path_is_escaped_in_the_definition() {
        let xml = task_xml(r"C:\R&D <x>\kamoi.exe", "--task", "S-1-5-21-1", true);
        assert!(xml.contains(r"<Command>C:\R&amp;D &lt;x&gt;\kamoi.exe</Command>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
    }

    #[test]
    fn the_sid_is_that_of_a_user() {
        assert!(user_sid().unwrap().starts_with("S-1-5-"));
    }
}
