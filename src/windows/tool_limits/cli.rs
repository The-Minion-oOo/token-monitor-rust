use std::env;
use std::ffi::OsString;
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

use super::{BailianSite, Error, Source};
use crate::windows::child_job::ChildJob;
use crate::windows::proxy;

const OUTPUT_LIMIT: usize = 256 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What any of these CLIs can need: its home, where it finds other programs and
/// certificates, and the proxy.
const ENVIRONMENT: [&str; 20] = [
    "USERPROFILE",
    "HOME",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATH",
    "TEMP",
    "TMP",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
];

/// The Bailian CLI's own variables.
const BAILIAN: [&str; 2] = ["BAILIAN_", "DASHSCOPE_"];
/// The team check reads the account that is signed in. An API key in a `DASHSCOPE_` variable
/// could be another one's.
pub(super) const BAILIAN_TEAM: [&str; 1] = ["BAILIAN_"];

fn allowed(name: &str, own: &[&str]) -> bool {
    let name = name.to_ascii_uppercase();
    ENVIRONMENT.contains(&name.as_str()) || own.iter().any(|own| name.starts_with(own))
}

/// The CLI with those variables and its own, whose names start with `own`. The others can
/// hold the keys of other providers.
fn command(exe: &Path, own: &[&str]) -> Result<Command, Error> {
    let mut command = Command::new(exe);
    command
        .env_clear()
        .envs(env::vars_os().filter(|(name, _)| allowed(&name.to_string_lossy(), own)));
    proxy::apply(&mut command).map_err(|_| Error::Unavailable)?;
    Ok(command)
}

pub(super) fn bailian(exe: &Path, own: &[&str]) -> Result<Command, Error> {
    let mut command = command(exe, own)?;
    command
        .env("DASHSCOPE_QUIET", "1")
        .env("NO_UPDATE_NOTIFIER", "1")
        .env("DO_NOT_TRACK", "1");
    if let Some(config_dir) = bailian_config_dir(env::var_os("BAILIAN_CONFIG_DIR"))? {
        command.env("BAILIAN_CONFIG_DIR", config_dir);
    }
    Ok(command)
}

pub(super) fn check(source: Source, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
    if let Some(args) = bailian_usage_args(source) {
        let exe = bailian_executable().ok_or(Error::MissingCli)?;
        let mut command = bailian(&exe, &BAILIAN)?;
        command.args(args);
        return run_command(command, Duration::from_secs(15), cancel);
    }
    if source == Source::Ark {
        let exe = ark_executable().ok_or(Error::MissingCli)?;
        return run(
            &exe,
            &["ARK", "VOLC"],
            &["usage", "plan", "--format", "json"],
            ("ARKCLI_NO_UPDATE_NOTIFIER", "1"),
            Duration::from_secs(10),
            cancel,
        );
    }
    let (name, own, minimum, update) = match source {
        Source::Antigravity => {
            let update = ("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
            ("agy", "AGY_", (1, 5, 22), update)
        }
        // Without its other variables it uses the account in the sign-in file of that folder.
        Source::Grok => ("grok", "GROK_HOME", (2, 0, 0), ("NO_COLOR", "1")),
        Source::Muse => ("muse", "MUSE_", (1, 4, 13), ("MUSE_NO_AUTO_UPDATE", "1")),
        _ => return Err(Error::Unavailable),
    };
    let exe = executable(name).ok_or(Error::MissingCli)?;
    let run = |args, seconds| {
        run(
            &exe,
            &[own],
            args,
            update,
            Duration::from_secs(seconds),
            cancel,
        )
    };
    let mut version_text = run(&["--version"][..], 3)?;
    if source == Source::Grok {
        version_text = without_build(&version_text);
    }
    if !version(&version_text, name).is_some_and(|version| version >= minimum) {
        return Err(Error::OldCli);
    }
    run(&["usage", "--json"][..], 20)
}

/// Grok writes its build after the number, as in `grok 2.1.0 (1a2b3c)`.
fn without_build(version: &[u8]) -> Vec<u8> {
    let words = version.split(u8::is_ascii_whitespace);
    words.take(2).collect::<Vec<_>>().join(&b' ')
}

fn bailian_usage_args(source: Source) -> Option<&'static [&'static str]> {
    Some(match source {
        Source::AlibabaToken(BailianSite::Profile) => &["usage", "token-plan", "--output", "json"],
        Source::AlibabaToken(BailianSite::China) => &[
            "usage",
            "token-plan",
            "--console-region",
            "cn-beijing",
            "--console-site",
            "domestic",
            "--output",
            "json",
        ],
        Source::AlibabaToken(BailianSite::International) => &[
            "usage",
            "token-plan",
            "--console-region",
            "ap-southeast-1",
            "--console-site",
            "international",
            "--output",
            "json",
        ],
        Source::AlibabaCoding => &["usage", "coding-plan", "--output", "json"],
        _ => return None,
    })
}

pub(super) fn bailian_executable() -> Option<PathBuf> {
    executable("bl")
        .or_else(|| executable("bailian"))
        .or_else(|| {
            [
                env::var_os("BAILIAN_SHARE_DIR").map(PathBuf::from),
                env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("bailian-cli")),
            ]
            .into_iter()
            .flatten()
            .filter(|root| root.is_absolute())
            .map(|root| root.join("bin/bl.exe"))
            .find(|path| path.is_file())
        })?
        .canonicalize()
        .ok()
}

pub(super) fn bailian_config_dir(path: Option<OsString>) -> Result<Option<PathBuf>, Error> {
    path.filter(|path| !path.is_empty())
        .map(std::path::absolute)
        .transpose()
        .map_err(|_| Error::Unavailable)
}

fn ark_executable() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let app_data = env::var_os("APPDATA").map(PathBuf::from);
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let home = env::var_os("USERPROFILE").map(PathBuf::from);
    env::split_paths(&path)
        .chain(app_data.map(|path| path.join("npm")))
        .chain(
            local
                .iter()
                .flat_map(|path| [path.join("npm"), path.join("pnpm")]),
        )
        .chain(
            home.iter()
                .flat_map(|path| [path.join(".npm-global"), path.join(".local/bin")]),
        )
        .filter(|dir| dir.is_absolute())
        .flat_map(ark_candidates)
        .find(|exe| exe.is_file())
}

fn ark_candidates(dir: PathBuf) -> [PathBuf; 4] {
    let (cpu, binary) = if cfg!(target_arch = "aarch64") {
        ("arm64", "arkcli-windows-arm64.exe")
    } else {
        ("x64", "arkcli-windows-amd64.exe")
    };
    let packages = dir.join("node_modules/@volcengine");
    let wrapper = packages.join("ark-cli");
    let native = format!("ark-cli-win32-{cpu}/bin/{binary}");
    [
        dir.join("arkcli.exe"),
        wrapper.join("bin").join(binary),
        wrapper.join("node_modules/@volcengine").join(&native),
        packages.join(native),
    ]
}

pub(super) fn executable(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let filename = format!("{name}.exe");
    let home = env::var_os("USERPROFILE").map(PathBuf::from);
    env::split_paths(&path)
        .chain(
            home.iter()
                .flat_map(|home| [".local/bin", ".grok/bin"].map(|dir| home.join(dir))),
        )
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&filename))
        .find(|path| path.is_file())
}

pub(super) fn version(bytes: &[u8], name: &str) -> Option<(u32, u32, u32)> {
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
    own: &[&str],
    args: &[&str],
    (flag, value): (&str, &str),
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    let mut command = command(exe, own)?;
    command.args(args).env(flag, value);
    run_command(command, timeout, cancel)
}

pub(super) fn run_command(
    mut command: Command,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let mut child = command
        .current_dir(env::temp_dir())
        .env_remove(crate::hub::SECRET_ENV)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Error::Unavailable)?;
    let job = ChildJob::attach(child.as_raw_handle());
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
    // A timeout or cancel also ends whatever a launcher started.
    match job {
        Some(job) if result.is_ok() => job.release(),
        job => drop(job),
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cli_gets_no_variable_it_has_no_use_for() {
        let exe = Path::new("fixture.exe");
        let names = |command: &Command| -> Vec<_> {
            let set = command.get_envs().filter(|(_, value)| value.is_some());
            set.map(|(name, _)| name.to_string_lossy().to_ascii_uppercase())
                .collect()
        };
        // Cargo sets these for a test, so they stand for what a shell has.
        assert!(env::var_os("CARGO_MANIFEST_DIR").is_some());
        let plain = names(&command(exe, &["AGY_"]).unwrap());
        assert!(
            plain
                .iter()
                .all(|name| ENVIRONMENT.contains(&name.as_str()))
        );
        assert!(plain.iter().any(|name| name == "SYSTEMROOT"));
        let own = names(&command(exe, &["CARGO_"]).unwrap());
        assert!(own.iter().any(|name| name == "CARGO_MANIFEST_DIR"));
        let bailian = names(&bailian(exe, &BAILIAN_TEAM).unwrap());
        assert!(!bailian.iter().any(|name| name.starts_with("CARGO_")));
        assert!(bailian.iter().any(|name| name == "DO_NOT_TRACK"));
        for (name, team) in [("BAILIAN_CONFIG_DIR", true), ("DASHSCOPE_API_KEY", false)] {
            assert!(allowed(name, &BAILIAN));
            assert_eq!(allowed(name, &BAILIAN_TEAM), team);
        }
    }

    const CHILD_ROLE: &str = "TOKEN_MONITOR_CLI_FIXTURE_ROLE";
    const CHILD_FILE: &str = "TOKEN_MONITOR_CLI_FIXTURE_FILE";
    const CHILD_TEST: &str = "windows::tool_limits::cli::tests::child_process_fixture";

    fn fixture(role: &str, file: &Path) -> Command {
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args(["--exact", CHILD_TEST, "--nocapture"])
            .env(CHILD_ROLE, role)
            .env(CHILD_FILE, file);
        command
    }

    #[test]
    #[allow(clippy::zombie_processes)] // One role leaves its child running on purpose.
    fn child_process_fixture() {
        let Ok(role) = env::var(CHILD_ROLE) else {
            return;
        };
        let file = PathBuf::from(env::var_os(CHILD_FILE).unwrap());
        if role == "sleeper" {
            // The test header is printed by now, so a closed pipe cannot end this process.
            std::fs::write(&file, std::process::id().to_string()).unwrap();
            thread::sleep(Duration::from_secs(20));
            return;
        }
        let mut child = fixture("sleeper", &file).spawn().unwrap();
        if role == "waits" {
            child.wait().unwrap();
        }
        while std::fs::read_to_string(&file).unwrap_or_default() != child.id().to_string() {
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_timed_out_command_ends_its_children_and_a_finished_one_leaves_them() {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        };

        let root = tempfile::tempdir().unwrap();
        for (role, ended) in [("waits", true), ("leaves", false)] {
            let file = root.path().join(role);
            let watched = file.clone();
            // Open the grandchild while it is alive, so a reused ID cannot match.
            let watcher = thread::spawn(move || {
                let start = Instant::now();
                loop {
                    assert!(start.elapsed() < Duration::from_secs(20));
                    let id = std::fs::read_to_string(&watched).unwrap_or_default();
                    if let Ok(id) = id.parse() {
                        let access = PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
                        let process = unsafe { OpenProcess(access, 0, id) };
                        assert!(!process.is_null());
                        break unsafe { OwnedHandle::from_raw_handle(process) };
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            });
            let limit = Duration::from_secs(if ended { 3 } else { 10 });
            let result = run_command(fixture(role, &file), limit, &AtomicBool::new(false));
            assert_eq!(result.is_err(), ended);
            let process = watcher.join().unwrap();
            let state = unsafe {
                let state =
                    WaitForSingleObject(process.as_raw_handle(), if ended { 2_000 } else { 100 });
                TerminateProcess(process.as_raw_handle(), 0);
                state
            };
            assert_eq!(state, if ended { WAIT_OBJECT_0 } else { WAIT_TIMEOUT });
        }
    }

    #[test]
    fn bailian_resolves_the_parent_profiles_directory_before_changing_the_child_directory() {
        let expected = std::env::current_dir().unwrap().join("fixture-profiles");
        assert_eq!(
            bailian_config_dir(Some("fixture-profiles".into())).unwrap(),
            Some(expected.clone())
        );
        assert_eq!(
            bailian_config_dir(Some(expected.clone().into_os_string())).unwrap(),
            Some(expected)
        );
        assert_eq!(bailian_config_dir(Some("".into())).unwrap(), None);
    }

    #[test]
    fn bailian_personal_uses_only_the_explicit_console_site_flags() {
        assert_eq!(
            bailian_usage_args(Source::AlibabaToken(BailianSite::Profile)).unwrap(),
            ["usage", "token-plan", "--output", "json"]
        );
        assert_eq!(
            bailian_usage_args(Source::AlibabaToken(BailianSite::China)).unwrap(),
            [
                "usage",
                "token-plan",
                "--console-region",
                "cn-beijing",
                "--console-site",
                "domestic",
                "--output",
                "json"
            ]
        );
        assert_eq!(
            bailian_usage_args(Source::AlibabaToken(BailianSite::International)).unwrap(),
            [
                "usage",
                "token-plan",
                "--console-region",
                "ap-southeast-1",
                "--console-site",
                "international",
                "--output",
                "json"
            ]
        );
        assert_eq!(
            bailian_usage_args(Source::AlibabaCoding).unwrap(),
            ["usage", "coding-plan", "--output", "json"]
        );
        assert!(bailian_usage_args(Source::AlibabaTeam).is_none());
    }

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
        let grok = without_build(b"grok 2.1.0 (1a2b3c)\r\n");
        assert_eq!(version(&grok, "grok"), Some((2, 1, 0)));
        assert_eq!(version(&without_build(b"grok 2.1.0-rc 1"), "grok"), None);
    }
}
