//! A security descriptor that lets the current user in and nobody else.

use std::ffi::c_void;
use std::io;
use syphon_host::transport::current_user_sid;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};

/// Owner and sole access: the current user.
pub(crate) struct OwnerOnly(*mut c_void);

// An immutable block of memory, read by Windows when something is created with it.
unsafe impl Send for OwnerOnly {}
unsafe impl Sync for OwnerOnly {}

impl OwnerOnly {
    /// `access` is the SDDL entry without its account, such as `A;;GA`.
    pub(crate) fn new(access: &str) -> io::Result<Self> {
        let sid = current_user_sid()?;
        let text: Vec<u16> = format!("O:{sid}D:P({access};;;{sid})").encode_utf16().chain(Some(0)).collect();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: `text` is terminated, and `descriptor` receives an allocation freed on drop.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    pub(crate) fn descriptor(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for OwnerOnly {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion in `new`.
        unsafe { LocalFree(self.0) };
    }
}
