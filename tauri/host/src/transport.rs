//! Per-user local transport to the desktop app.
//! Windows: named pipe, with the server process pinned to the expected executable
//! before any request byte is written. Other platforms: not implemented in this spike.

use std::io;
use std::time::Instant;

#[cfg(windows)]
pub use windows_impl::*;

#[cfg(not(windows))]
pub use other_impl::*;

/// The pipe the Rust app listens on: the C# app's name with a suffix, so both can run side by side.
/// The host and the app both take it from here, so they cannot drift apart.
pub fn rust_pipe_name() -> io::Result<String> {
    Ok(format!("{}.Rust", default_pipe_name()?))
}

#[cfg(not(windows))]
mod other_impl {
    use super::*;
    pub struct Conn;
    impl io::Read for Conn {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
    impl io::Write for Conn {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    pub fn default_pipe_name() -> io::Result<String> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn connect(_: &str, _: Instant, _: &str) -> io::Result<Conn> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn make_std_handles_private() {}
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs::{File, OpenOptions};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{CloseHandle, SetHandleInformation, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW};

    pub struct Conn(File);
    impl io::Read for Conn {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }
    impl io::Write for Conn {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    pub fn current_user_sid() -> io::Result<String> {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let result = (|| {
                let mut needed = 0u32;
                GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
                let mut buffer = vec![0u8; needed as usize];
                if GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let user = &*(buffer.as_ptr() as *const TOKEN_USER);
                let mut text: *mut u16 = std::ptr::null_mut();
                if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let mut len = 0;
                while *text.add(len) != 0 {
                    len += 1;
                }
                let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
                windows_sys::Win32::Foundation::LocalFree(text.cast());
                Ok(sid)
            })();
            CloseHandle(token);
            result
        }
    }

    /// "Syphon.Browser." + first 24 hex characters of SHA-256(user SID), as in BrowserProtocol.PipeName.
    pub fn default_pipe_name() -> io::Result<String> {
        let digest = hex::encode(Sha256::digest(current_user_sid()?.as_bytes()));
        Ok(format!("Syphon.Browser.{}", &digest[..24]))
    }

    fn normalize(p: &str) -> String {
        let p = p.strip_prefix(r"\\?\").unwrap_or(p);
        // The same file can be named with 8.3 short names (an installer run from a temporary folder
        // writes them), so both sides are resolved to the real path when it exists.
        let abs: PathBuf = std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(Path::new(p)).unwrap_or_else(|_| PathBuf::from(p)));
        let text = abs.to_string_lossy().into_owned();
        text.strip_prefix(r"\\?\").unwrap_or(&text).replace('/', "\\").to_ascii_lowercase()
    }

    /// Pin the process behind this connected pipe, not a PID claimed in its JSON.
    fn verify_server(file: &File, expected: &str) -> io::Result<()> {
        let rejected = || io::Error::new(io::ErrorKind::PermissionDenied, "Syphon could not verify the desktop connection. No browser request was sent.");
        if expected.trim().is_empty() || !Path::new(expected).is_absolute() {
            return Err(rejected());
        }
        unsafe {
            let handle = file.as_raw_handle() as HANDLE;
            let mut pid = 0u32;
            if GetNamedPipeServerProcessId(handle, &mut pid) == 0 || pid == 0 {
                return Err(rejected());
            }
            let process = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
            if process.is_null() {
                return Err(rejected());
            }
            let outcome = (|| {
                let mut image = vec![0u16; 32768];
                let mut length = image.len() as u32;
                if QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut length) == 0 {
                    return false;
                }
                let actual = String::from_utf16_lossy(&image[..length as usize]);
                let mut status = 0u32;
                let mut again = 0u32;
                normalize(&actual) == normalize(expected)
                    && GetExitCodeProcess(process, &mut status) != 0
                    && status == 259 // STILL_ACTIVE
                    && GetNamedPipeServerProcessId(handle, &mut again) != 0
                    && again == pid
            })();
            CloseHandle(process);
            if !outcome {
                return Err(rejected());
            }
        }
        Ok(())
    }

    /// Wait for the pipe to exist (the receiver may still be starting) until `by`.
    pub fn connect(name: &str, by: Instant, expected: &str) -> io::Result<Conn> {
        let path = format!(r"\\.\pipe\{name}");
        loop {
            match OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => {
                    verify_server(&file, expected)?;
                    return Ok(Conn(file));
                }
                // 2 = pipe not created yet, 231 = all instances busy: both clear on their own.
                Err(e) if matches!(e.raw_os_error(), Some(2) | Some(231)) && Instant::now() < by => std::thread::sleep(Duration::from_millis(25)),
                Err(e) if matches!(e.raw_os_error(), Some(2) | Some(231)) => return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out waiting for Syphon")),
                Err(e) => return Err(e),
            }
        }
    }

    pub fn make_std_handles_private() {
        unsafe {
            for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                let handle = GetStdHandle(which);
                if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                    SetHandleInformation(handle, 1, 0); // clear HANDLE_FLAG_INHERIT
                }
            }
        }
    }
}
