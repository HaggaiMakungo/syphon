//! The browser's cookies as a file for yt-dlp: `MediaCookieSession.cs`.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use syphon_engine::{Cookie, RequestContext};

/// A cookies file in a folder only the current user can open. Both go when this is dropped.
pub struct CookieFile {
    folder: PathBuf,
    file: PathBuf,
}

impl CookieFile {
    pub fn new(context: &RequestContext) -> io::Result<Self> {
        let folder = std::env::temp_dir().join(format!("Syphon-Media-{}", uuid::Uuid::new_v4().simple()));
        create_private(&folder)?;
        let jar = Self { file: folder.join("cookies.txt"), folder };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |t| t.as_secs() as f64);
        let mut text = String::from("# Netscape HTTP Cookie File\n");
        for cookie in context.cookies.iter().filter(|c| c.expires.is_none_or(|at| at > now) && fits_one_line(c)) {
            let domain = cookie.domain.trim_start_matches('.');
            let (dot, subdomains) = if cookie.host_only { ("", "FALSE") } else { (".", "TRUE") };
            let secure = if cookie.secure { "TRUE" } else { "FALSE" };
            let expiry = cookie.expires.map_or(0, |at| at.min(253_402_300_799.0) as i64);
            text.push_str(&format!("{dot}{domain}\t{subdomains}\t{}\t{secure}\t{expiry}\t{}\t{}\n", cookie.path, cookie.name, cookie.value));
        }
        std::fs::File::create_new(&jar.file)?.write_all(text.as_bytes())?;
        Ok(jar)
    }

    pub fn path(&self) -> &Path {
        &self.file
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        // The folder is new and ours alone, so anything yt-dlp left in it goes too.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A tab or line break would shift the fields of the file.
fn fits_one_line(cookie: &Cookie) -> bool {
    [&cookie.name, &cookie.value, &cookie.domain, &cookie.path].iter().all(|field| !field.chars().any(char::is_control))
}

#[cfg(windows)]
fn create_private(folder: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

    let owner = crate::security::OwnerOnly::new("A;OICI;FA")?;
    let name: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: owner.descriptor(), bInheritHandle: 0 };
    // SAFETY: the name is terminated, and the descriptor outlives the call, which copies it.
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn create_private(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(folder)
}
