//! Starting, watching and closing other programs.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessIoCounters, OpenEventW, SetEvent, TerminateProcess, WaitForSingleObject, EVENT_MODIFY_STATE, IO_COUNTERS,
};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

/// Syphon listens for this while it runs, and quits the way its tray menu does.
pub const CLOSE_EVENT: &str = r"Local\Syphon.SetupClose";
/// The programs the installer refuses to replace while they run.
const NAMES: [&str; 3] = ["syphon.exe", "syphon-host.exe", "syphon.nativehost.exe"];

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

pub struct Running(OwnedHandle);

impl Running {
    /// The exit code, once it has ended.
    pub fn wait(&self, millis: u32) -> Option<u32> {
        let handle = self.0.as_raw_handle();
        let mut code = 0;
        unsafe { (WaitForSingleObject(handle, millis) == WAIT_OBJECT_0 && GetExitCodeProcess(handle, &mut code) != 0).then_some(code) }
    }

    pub fn finish(&self) -> u32 {
        loop {
            if let Some(code) = self.wait(1000) {
                return code;
            }
        }
    }

    pub fn stop(&self) {
        unsafe { TerminateProcess(self.0.as_raw_handle(), 1) };
        self.wait(10_000);
    }

    /// Bytes it has written so far, if Windows will say.
    pub fn written(&self) -> Option<u64> {
        let mut counters: IO_COUNTERS = unsafe { std::mem::zeroed() };
        unsafe { (GetProcessIoCounters(self.0.as_raw_handle(), &mut counters) != 0).then_some(counters.WriteTransferCount) }
    }
}

/// Starts the installer as this user. Without the setting it would ask administrators for approval it does not need.
pub fn start(program: &Path, args: &str, temp: Option<&Path>) -> io::Result<Running> {
    let mut command = Command::new(program);
    command.raw_arg(args).env("__COMPAT_LAYER", "RunAsInvoker");
    if let Some(temp) = temp {
        command.env("TEMP", temp).env("TMP", temp);
    }
    Ok(Running(command.spawn()?.into()))
}

/// Starts a program through Windows, asking for administrator approval if `approve`.
pub fn shell(program: &Path, args: &str, approve: bool, hidden: bool) -> io::Result<Running> {
    let (verb, file, args) = (wide(if approve { "runas" } else { "open" }), wide(program), wide(args));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = args.as_ptr();
    info.nShow = if hidden { SW_HIDE } else { SW_SHOWNORMAL };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        return Err(if error.raw_os_error() == Some(1223) { io::Error::other("Administrator approval was declined. Nothing was changed.") } else { error });
    }
    if info.hProcess.is_null() {
        return Err(io::Error::other("Windows did not start the program."));
    }
    Ok(Running(unsafe { OwnedHandle::from_raw_handle(info.hProcess) }))
}

/// Whether any of Syphon's programs is running.
pub fn syphon_running() -> bool {
    let mut found = false;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more && !found {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
            found = NAMES.contains(&name.as_str());
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    found
}

/// Asks Syphon to save and quit, and waits until it has.
pub fn close_syphon() -> Result<(), String> {
    if !syphon_running() {
        return Ok(());
    }
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, wide(CLOSE_EVENT).as_ptr());
        if event.is_null() {
            return Err("Close Syphon from the system tray before changing this installation.".into());
        }
        SetEvent(event);
        CloseHandle(event);
    }
    for _ in 0..120 {
        if !syphon_running() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err("Syphon is still closing. Wait a moment, then try again.".into())
}

/// For an update Syphon started: it is quitting already, so wait for that, and only then ask it to.
pub fn wait_for_syphon(seconds: u32) -> Result<(), String> {
    for _ in 0..seconds * 4 {
        if !syphon_running() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    close_syphon()
}

/// Free bytes on the drive a folder is, or will be, on.
pub fn free(path: &Path) -> Option<u64> {
    let existing: PathBuf = path.ancestors().find(|p| p.exists())?.into();
    let mut bytes = 0;
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide(existing).as_ptr(), &mut bytes, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(bytes)
}
