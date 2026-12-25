//! The parts of ChatGPT that run tasks on this computer. Each is a `codex exec-server` process,
//! whose command line names the environment that the server knows it by. A folder alone proves
//! nothing, because another computer can have the same one.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

/// The environments that run here, or `None` when the processes can't be listed.
pub(super) fn environments() -> Option<BTreeSet<String>> {
    let lines = command_lines("codex.exe")?;
    Some(lines.iter().filter_map(|line| environment(line)).collect())
}

/// The command lines of the processes with this name.
fn command_lines(program: &str) -> Option<Vec<Vec<u16>>> {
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
            if name.eq_ignore_ascii_case(program) {
                found.extend(command_line(entry.th32ProcessID));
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

/// The environment of `codex [-c name=value]... exec-server --environment-id <id>`. Any other
/// command can hold these words as an argument.
fn environment(line: &[u16]) -> Option<String> {
    debug_assert_eq!(line.last(), Some(&0));
    let mut count = 0;
    // The line ends with a zero. The system allocates the list, whose items also end with one.
    let words: Vec<String> = unsafe {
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
        words
    };
    let mut words = words.iter().map(String::as_str);
    let program = words.next()?.rsplit(['\\', '/']).next()?;
    if !["codex", "codex.exe"]
        .iter()
        .any(|name| program.eq_ignore_ascii_case(name))
    {
        return None;
    }
    let mut word = words.next()?;
    while matches!(word, "-c" | "--config") {
        words.next()?.split_once('=')?;
        word = words.next()?;
    }
    if word != "exec-server" {
        return None;
    }
    words.find(|&word| word == "--environment-id")?;
    let id = words.next()?;
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || b"_-".contains(&byte);
    (!id.is_empty() && id.bytes().all(valid)).then(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_process_that_runs_tasks_names_its_environment() {
        let read = |line: &str| {
            let line: Vec<_> = line.encode_utf16().chain([0]).collect();
            environment(&line)
        };
        for line in [
            "codex exec-server --environment-id env_1-a",
            r#""C:\Program Files\ChatGPT\codex.exe" exec-server --port 0 --environment-id "env_1-a""#,
            r#"C:\apps\Codex.EXE -c forced_login_method=\"chatgpt\" --config "a.b=c d" exec-server --environment-id env_1-a --more"#,
        ] {
            assert_eq!(read(line).as_deref(), Some("env_1-a"), "{line}");
        }
        for line in [
            "codex exec-server",
            "codex exec-server --environment-id",
            "codex exec-server --environment-id a/b",
            "codex exec codex exec-server --environment-id env_1-a",
            "codex -c exec-server --environment-id env_1-a",
            "cmd /c codex exec-server --environment-id env_1-a",
            r"C:\codex.exe\other.exe exec-server --environment-id env_1-a",
        ] {
            assert_eq!(read(line), None, "{line}");
        }
    }

    #[test]
    fn the_command_line_of_a_process_can_be_read() {
        let program = std::env::current_exe().unwrap();
        let name = program.file_name().unwrap().to_str().unwrap();
        let own = command_line(std::process::id()).unwrap();
        let text = String::from_utf16_lossy(&own);
        assert!(text.contains(program.file_stem().unwrap().to_str().unwrap()));
        assert!(command_lines(name).unwrap().contains(&own));
    }
}
