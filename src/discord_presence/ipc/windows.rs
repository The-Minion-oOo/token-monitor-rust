use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

pub(super) fn connect(name: &str) -> io::Result<NamedPipeClient> {
    let pipe = ClientOptions::new().open(name)?;
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let server = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    let server_user = user(server.as_raw_handle())?;
    let current_user = user(unsafe { GetCurrentProcess() })?;
    if unsafe { EqualSid(server_user.sid(), current_user.sid()) } == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(pipe)
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        Err(io::Error::last_os_error())
    } else {
        // The handle was created for this caller and is closed when the owner drops.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

struct User(Vec<usize>);

impl User {
    fn sid(&self) -> windows_sys::Win32::Security::PSID {
        // The buffer is pointer-aligned and GetTokenInformation initialized a TOKEN_USER in it.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

fn user(process: HANDLE) -> io::Result<User> {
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
    Ok(User(aligned))
}
