pub(crate) use crate::windows::child_job::ChildJob;
use std::ffi::{OsString, c_void};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, PipeReader};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Component, Components, Path, PathBuf, Prefix};
use std::process::{Child, Command};
use std::ptr::null_mut;
use std::time::{Duration, SystemTime};
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, FILETIME, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
    FILE_FLAG_OPEN_REPARSE_POINT, FileBasicInfo, GetDriveTypeW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, SYNCHRONIZE,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessIdOfThread, GetProcessTimes, OpenProcess,
    OpenThread, PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SUSPEND_RESUME, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    CommandLineToArgvW, FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData,
    SHGetKnownFolderPath,
};

/// Starts a command without a window.
pub(crate) fn in_background(command: &mut Command) -> &mut Command {
    command.creation_flags(CREATE_NO_WINDOW)
}

/// Ends a command and everything it starts once the job is dropped.
pub(crate) fn child_job(child: &Child) -> Option<ChildJob> {
    ChildJob::attach(child.as_raw_handle())
}

/// Starts a command whose children can't leave its job, because it runs only once it is in it.
pub(crate) async fn spawn_in_job(
    mut command: tokio::process::Command,
) -> Option<(tokio::process::Child, ChildJob)> {
    command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    let mut child = command.spawn().ok()?;
    drop(command);
    if let Some(job) = child.raw_handle().and_then(ChildJob::attach)
        && child.id().is_some_and(resume_primary_thread)
    {
        return Some((child, job));
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), child.kill()).await;
    None
}

fn resume_primary_thread(pid: u32) -> bool {
    // The child has not executed. Verify the owner of its only thread before resuming it.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut primary = None;
        let mut next = Thread32First(snapshot.as_raw_handle(), &mut entry);
        while next != 0 {
            if entry.th32OwnerProcessID == pid && primary.replace(entry.th32ThreadID).is_some() {
                return false;
            }
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            next = Thread32Next(snapshot.as_raw_handle(), &mut entry);
        }
        let Some(thread_id) = primary else {
            return false;
        };
        let thread = OpenThread(
            THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
            0,
            thread_id,
        );
        if thread.is_null() {
            return false;
        }
        let thread = OwnedHandle::from_raw_handle(thread);
        GetProcessIdOfThread(thread.as_raw_handle()) == pid
            && ResumeThread(thread.as_raw_handle()) == 1
    }
}

/// How many bytes can be read from a pipe without waiting. None are left once it is closed.
pub(crate) fn waiting(pipe: &PipeReader) -> io::Result<usize> {
    let mut available = 0;
    // The call reads nothing and only fills in the count.
    let ready = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    };
    if ready == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_BROKEN_PIPE as i32) {
            return Err(error);
        }
    }
    Ok(available as usize)
}

/// Whether a path is the file or folder itself and not a link to one.
pub(crate) fn ordinary(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

/// Opens a file for reading, but not through a link.
pub(crate) fn open_ordinary(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Whether an open file is still the one at this path, with no link on the way.
pub(crate) fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    let expected: Vec<_> = path.as_os_str().encode_wide().collect();
    let mut actual = vec![0; expected.len() + 1];
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            actual.as_mut_ptr(),
            actual.len() as u32,
            0,
        )
    };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(actual.get(..length as usize) == Some(expected.as_slice()))
}

/// Creates or opens a file that nobody else can open while it stays open here.
pub(crate) fn open_alone(path: &Path) -> io::Result<File> {
    File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
}

/// Tells the versions of a file apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    volume: u32,
    index: (u32, u32),
    size: u64,
    pub(crate) modified: SystemTime,
    changed: i64,
}

impl FileStamp {
    pub(crate) fn read(file: &File) -> io::Result<Self> {
        let mut identity = BY_HANDLE_FILE_INFORMATION::default();
        let mut basic = FILE_BASIC_INFO::default();
        // Both calls borrow an open handle and write to stack buffers of the documented sizes.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut identity) } == 0
            || unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileBasicInfo,
                    (&mut basic as *mut FILE_BASIC_INFO).cast::<c_void>(),
                    std::mem::size_of_val(&basic) as u32,
                )
            } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let meta = file.metadata()?;
        Ok(Self {
            volume: identity.dwVolumeSerialNumber,
            index: (identity.nFileIndexHigh, identity.nFileIndexLow),
            size: meta.len(),
            modified: meta.modified()?,
            changed: basic.ChangeTime,
        })
    }
}

/// The hash that a WebSocket answers a key with.
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut hash = [0_u8; 20];
    // Both buffers have the length that goes with them. A failure leaves zeros, which no
    // server answers.
    unsafe {
        BCryptHash(
            BCRYPT_SHA1_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            data.len() as u32,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    hash
}

pub(crate) use std::path::absolute;

/// The exact path as numbers, for keys that must not mix up two paths.
pub(crate) fn path_units(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().collect()
}

/// Whether a folder on a drive of this computer exists. `None` when the path leaves the
/// computer, goes through a link or isn't a folder.
pub(crate) fn local_directory(path: &Path) -> Option<bool> {
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_RAMDISK: u32 = 6;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    if !matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_RAMDISK
    ) {
        return None;
    }

    let parents: Vec<_> = path.ancestors().filter(|dir| dir.is_absolute()).collect();
    for dir in parents.into_iter().rev() {
        match fs::symlink_metadata(dir) {
            Ok(info) if info.is_dir() && ordinary(&info) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(false),
            _ => return None,
        }
    }
    Some(true)
}

/// Whether the system resolved a path on a drive of this computer to itself.
pub(crate) fn same_directory(expected: &Path, resolved: &Path) -> bool {
    fn disk_and_parts(path: &Path) -> Option<(u8, Components<'_>)> {
        if !path.is_absolute() {
            return None;
        }
        let mut parts = path.components();
        let Component::Prefix(prefix) = parts.next()? else {
            return None;
        };
        let (Prefix::Disk(disk) | Prefix::VerbatimDisk(disk)) = prefix.kind() else {
            return None;
        };
        Some((disk.to_ascii_uppercase(), parts))
    }

    let (Some((expected_disk, expected)), Some((resolved_disk, resolved))) =
        (disk_and_parts(expected), disk_and_parts(resolved))
    else {
        return false;
    };
    expected_disk == resolved_disk
        && expected
            .map(|part| part.as_os_str().to_ascii_lowercase())
            .eq(resolved.map(|part| part.as_os_str().to_ascii_lowercase()))
}

/// Where apps keep their settings below a home folder.
pub(crate) const ROAMING_FOLDER: &str = "AppData/Roaming";
/// Where apps keep their data below a home folder.
pub(crate) const LOCAL_FOLDER: &str = "AppData/Local";
/// The variables that name these two folders.
pub(crate) const ROAMING_VARIABLE: &str = "APPDATA";
pub(crate) const LOCAL_VARIABLE: &str = "LOCALAPPDATA";

pub(crate) fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut raw = null_mut();
    // The system returns a caller-owned, NUL-terminated UTF-16 path.
    let result = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut raw) };
    if raw.is_null() {
        return None;
    }
    let path = (result >= 0).then(|| unsafe {
        let len = (0..).take_while(|&index| *raw.add(index) != 0).count();
        PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, len)))
    });
    unsafe { CoTaskMemFree(raw.cast()) };
    path
}

/// The home folder of the signed-in user, whatever `USERPROFILE` says.
pub(crate) fn user_home() -> Option<PathBuf> {
    known_folder(&FOLDERID_Profile)
}

/// The same home folder, for what must not mistake a generated one for it.
pub(crate) fn own_home() -> Option<PathBuf> {
    user_home()
}

/// The variable with the home folder of the user.
pub(crate) const HOME_VARIABLE: &str = "USERPROFILE";

/// The folder where the apps of this user keep their settings.
pub(crate) fn roaming_app_data() -> Option<PathBuf> {
    known_folder(&FOLDERID_RoamingAppData).or_else(|| {
        std::env::var_os(ROAMING_VARIABLE)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    })
}

/// The folder where the apps of this user keep their data.
pub(crate) fn local_app_data() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData)
}

/// The name that Claude Code gives to this system and its process numbers.
pub(crate) fn process_domain() -> Option<String> {
    Some("win32".into())
}

/// When a process started, in milliseconds since 1970, or nothing if it doesn't run.
pub(crate) fn process_start(pid: u32) -> Option<i64> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let raw = handle.as_raw_handle();
    if unsafe { GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user) } == 0
        || unsafe { WaitForSingleObject(raw, 0) } != WAIT_TIMEOUT
    {
        return None;
    }
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    i64::try_from(ticks.checked_sub(116_444_736_000_000_000)? / 10_000).ok()
}

/// The words in the command lines of the processes that run this program.
pub(crate) fn command_lines(program: &str) -> Option<Vec<Vec<String>>> {
    let program = format!("{program}.exe");
    let mut found = Vec::new();
    // The snapshot is owned here, and the entry has the size it states.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while next != 0 {
            let end = entry.szExeFile.iter().position(|&unit| unit == 0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..end.unwrap_or(0)]);
            if name.eq_ignore_ascii_case(&program) {
                found.extend(command_line(entry.th32ProcessID).and_then(|line| words(&line)));
            }
            next = Process32NextW(snapshot.as_raw_handle(), &mut entry);
        }
    }
    Some(found)
}

/// The command line of a process, ending with a zero.
fn command_line(process: u32) -> Option<Vec<u16>> {
    // The system writes the text behind the structure that points to it, so the buffer is aligned
    // for the structure and outlives every use of it.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if process.is_null() {
            return None;
        }
        let process = OwnedHandle::from_raw_handle(process);
        let mut buffer = vec![0_u64; 9 * 1024];
        let read = NtQueryInformationProcess(
            process.as_raw_handle(),
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast::<c_void>(),
            size_of_val(buffer.as_slice()) as u32,
            null_mut(),
        );
        if read < 0 {
            return None;
        }
        let text = &*buffer.as_ptr().cast::<UNICODE_STRING>();
        if text.Buffer.is_null() {
            return None;
        }
        let text = std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / 2);
        Some(text.iter().copied().chain([0]).collect())
    }
}

/// The words of a command line that ends with a zero.
fn words(line: &[u16]) -> Option<Vec<String>> {
    debug_assert_eq!(line.last(), Some(&0));
    let mut count = 0;
    // The line ends with a zero. The system allocates the list, whose items also end with one.
    unsafe {
        let list = CommandLineToArgvW(line.as_ptr(), &mut count);
        if list.is_null() {
            return None;
        }
        let words = std::slice::from_raw_parts(list, count as usize).iter();
        let words = words
            .map(|&word| {
                let length = (0..).take_while(|&at| *word.add(at) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(word, length))
            })
            .collect();
        LocalFree(list.cast());
        Some(words)
    }
}

/// The words of a command line as Windows splits them.
#[cfg(test)]
pub(crate) fn split_command(line: &str) -> Vec<String> {
    words(&line.encode_utf16().chain([0]).collect::<Vec<_>>()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_of_a_process_can_be_read() {
        let program = std::env::current_exe().unwrap();
        let name = program.file_stem().unwrap().to_str().unwrap();
        let own = words(&command_line(std::process::id()).unwrap()).unwrap();
        assert!(own[0].contains(name));
        assert!(command_lines(name).unwrap().contains(&own));
    }

    #[test]
    fn a_resolved_folder_must_be_the_same_one_on_a_drive() {
        let expected = Path::new(r"C:\Example\Projects");
        assert!(same_directory(
            expected,
            Path::new(r"\\?\c:\example\Projects")
        ));
        assert!(!same_directory(
            expected,
            Path::new(r"\\?\C:\Example\Other")
        ));
        assert!(!same_directory(
            expected,
            Path::new(r"\\server\share\Projects")
        ));
    }
}
