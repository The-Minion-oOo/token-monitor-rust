use std::env;
use std::io::{self, Read};
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::ERROR_BROKEN_PIPE;
use windows_sys::Win32::System::Pipes::PeekNamedPipe;

use super::{Error, Source};

const OUTPUT_LIMIT: usize = 256 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(super) fn check(source: Source, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
    let (name, minimum, update_flag, update_value) = match source {
        Source::Antigravity => ("agy", (1, 5, 22), "AGY_CLI_DISABLE_AUTO_UPDATE", "true"),
        Source::Muse => ("muse", (1, 4, 13), "MUSE_NO_AUTO_UPDATE", "1"),
        _ => return Err(Error::Unavailable),
    };
    let exe = executable(name).ok_or(Error::MissingCli)?;
    let run = |args, seconds| {
        run(
            &exe,
            args,
            (update_flag, update_value),
            Duration::from_secs(seconds),
            cancel,
        )
    };
    let version_text = run(&["--version"][..], 3)?;
    if !version(&version_text, name).is_some_and(|version| version >= minimum) {
        return Err(Error::OldCli);
    }
    run(&["usage", "--json"][..], 20)
}

fn executable(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let filename = format!("{name}.exe");
    env::split_paths(&path)
        .chain(env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".local/bin")))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&filename))
        .find(|path| path.is_file())
}

fn version(bytes: &[u8], name: &str) -> Option<(u32, u32, u32)> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    let text = text
        .strip_prefix(name)
        .and_then(|suffix| suffix.strip_prefix(' '))
        .unwrap_or(text);
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    let mut number = || {
        let part = parts.next()?;
        (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse().ok())?
    };
    let parsed = (number()?, number()?, number()?);
    parts.next().is_none().then_some(parsed)
}

fn run(
    exe: &Path,
    args: &[&str],
    (flag, value): (&str, &str),
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let mut child = Command::new(exe)
        .args(args)
        .current_dir(env::temp_dir())
        .env(flag, value)
        .env_remove(crate::hub::SECRET_ENV)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Error::Unavailable)?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let result = (|| {
        let start = Instant::now();
        let mut output = Vec::new();
        let mut buffer = [0; 8192];
        while start.elapsed() < timeout && !cancel.load(Ordering::Relaxed) {
            let status = child.try_wait().map_err(|_| Error::Unavailable)?;
            let mut available = 0;
            // Only read bytes already in the pipe. A descendant holding stdout
            // open cannot keep this worker blocked after the command exits.
            let ready = unsafe {
                PeekNamedPipe(
                    stdout.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            };
            if ready == 0
                && io::Error::last_os_error().raw_os_error() != Some(ERROR_BROKEN_PIPE as i32)
            {
                return Err(Error::Unavailable);
            }
            if available != 0 {
                let count = (available as usize).min(buffer.len());
                if output.len() + count > OUTPUT_LIMIT {
                    return Err(Error::Invalid);
                }
                stdout
                    .read_exact(&mut buffer[..count])
                    .map_err(|_| Error::Unavailable)?;
                output.extend_from_slice(&buffer[..count]);
            } else if let Some(status) = status {
                return if status.success() {
                    Ok(output)
                } else {
                    Err(Error::CliFailed)
                };
            } else {
                thread::sleep(Duration::from_millis(25));
            }
        }
        Err(if cancel.load(Ordering::Relaxed) {
            Error::Unavailable
        } else {
            Error::Timeout
        })
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn rejects_unknown_and_prerelease_cli_versions() {
        for output in [
            b"1.5.23-rc.1".as_slice(),
            b"1.5.22 build 4",
            b"other 1.5.22",
            b"1.5",
            b"1.+5.22",
        ] {
            assert_eq!(version(output, "agy"), None);
        }
        assert_eq!(version(b"1.5.22\n", "agy"), Some((1, 5, 22)));
        assert_eq!(version(b"muse v1.4.13\n", "muse"), Some((1, 4, 13)));
    }
}
