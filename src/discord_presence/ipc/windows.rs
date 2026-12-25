use crate::windows::windows_user::{User, owned};
use std::io;
use std::os::windows::io::AsRawHandle;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows_sys::Win32::Security::EqualSid;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

pub(super) fn connect(name: &str) -> io::Result<NamedPipeClient> {
    let pipe = ClientOptions::new().open(name)?;
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let server = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    let server_user = User::of(server.as_raw_handle())?;
    let current_user = User::current()?;
    if unsafe { EqualSid(server_user.sid(), current_user.sid()) } == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(pipe)
}
