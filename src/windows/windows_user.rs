//! The Windows user a process runs as.

use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::{GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub(crate) struct User(Vec<usize>);

impl User {
    pub(crate) fn current() -> io::Result<Self> {
        Self::of(unsafe { GetCurrentProcess() })
    }

    pub(crate) fn of(process: HANDLE) -> io::Result<Self> {
        let mut raw_token = null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw_token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = owned(raw_token)?;
        let mut size = 0;
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
        let bytes = size as usize;
        if !(size_of::<TOKEN_USER>()..=64 * 1024).contains(&bytes) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut aligned = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                aligned.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(aligned))
    }

    /// Valid as long as this value.
    pub(crate) fn sid(&self) -> PSID {
        // The buffer is pointer-aligned and GetTokenInformation initialized a TOKEN_USER in it.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

pub(crate) fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        Err(io::Error::last_os_error())
    } else {
        // The handle was created for this caller and is closed when the owner drops.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}
