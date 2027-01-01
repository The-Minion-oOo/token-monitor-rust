use std::env;
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::{BailianSite, Error, Source};
use crate::platform::{HOME_VARIABLE, child_job, in_background, waiting};
use crate::windows::agy_accounts;
use crate::windows::codex_limits::claude::command::own_folder;
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use crate::windows::proxy;

const OUTPUT_LIMIT: usize = 256 * 1024;

/// What any of these CLIs can need: its home, where it finds other programs and
/// certificates, and the proxy.
const ENVIRONMENT: [&str; 27] = [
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
    // Without it `where` finds no program, and Claude Code opens no browser to sign in.
    "PATHEXT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "USER",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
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
pub(in crate::windows) fn command(exe: &Path, own: &[&str]) -> Result<Command, Error> {
    let mut command = Command::new(exe);
    command
        .env_clear()
        .envs(env::vars_os().filter(|(name, _)| allowed(&name.to_string_lossy(), own)));
    #[cfg(unix)]
    add_folder(&mut command, exe);
    proxy::apply(&mut command).map_err(|_| Error::Unavailable)?;
    Ok(command)
}

/// Many CLIs are scripts, and the program that runs them sits beside them.
#[cfg(unix)]
pub(in crate::windows) fn add_folder(command: &mut Command, exe: &Path) {
    let path = env::var_os("PATH").unwrap_or_default();
    let folders = env::split_paths(&path).chain(exe.parent().map(Path::to_owned));
    if let Ok(path) = env::join_paths(folders) {
        command.env("PATH", path);
    }
}

/// A command of the Antigravity CLI. With `home` it uses only the login in that folder.
pub(in crate::windows) fn agy(exe: &Path, home: Option<&Path>) -> Result<Command, Error> {
    // With them the CLI keeps its login in a file.
    let mut own = agy_accounts::REMOTE.to_vec();
    own.push("AGY_");
    let mut command = command(exe, &own)?;
    command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    if let Some(home) = home {
        let path = env::var_os("PATH").unwrap_or_default();
        let folders = exe.parent().map(Path::to_owned).into_iter();
        let path = env::join_paths(folders.chain(env::split_paths(&path)));
        command
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "true")
            .env("PATH", path.map_err(|_| Error::Unavailable)?);
    }
    Ok(command)
}

/// What the CLI reports of its account, or of the one in `home`.
pub(super) fn agy_usage(
    exe: &Path,
    home: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    let run = |args: &[&str], seconds| {
        let mut command = agy(exe, home)?;
        command.args(args);
        run_command(command, Duration::from_secs(seconds), cancel)
    };
    let version = version(&run(&["--version"], 3)?, "agy");
    // An older one takes the command for a question to a model.
    if version.is_none_or(|version| version < (1, 5, 22)) {
        return Err(Error::OldCli);
    }
    run(&["usage", "--json"], 20)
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

/// The Google account `agy` is signed in to, or the one in `home`. Its usage report doesn't say.
pub(in crate::windows) fn antigravity_account(
    exe: &Path,
    home: Option<&Path>,
    cancel: &AtomicBool,
) -> Option<(AccountIdentity, String)> {
    antigravity_account_with(|args, seconds| {
        let mut command = agy(exe, home).ok()?;
        command.args(args);
        let limit = Duration::from_secs(seconds);
        // It can write its help to either output.
        let run = if args[0] == "help" {
            Run::WithErrors
        } else {
            Run::Plain
        };
        let output = run_with(command, limit, cancel, run).ok()?;
        String::from_utf8(output).ok()
    })
}

/// A version without `--status` would start a sign-in instead, so its help is read first.
fn antigravity_account_with(
    mut run: impl FnMut(&[&str], u64) -> Option<String>,
) -> Option<(AccountIdentity, String)> {
    let help = run(&["help", "login"], 3)?;
    let mut flags = help
        .lines()
        .filter_map(|line| line.split_whitespace().next());
    if !flags.any(|flag| flag.trim_end_matches([',', ':']) == "--status") {
        return None;
    }
    let status = run(&["login", "--status"], 12)?.trim().to_lowercase();
    let status = status.strip_suffix('.').unwrap_or(&status);
    let email = status
        .strip_prefix("signed in as ")?
        .strip_suffix(" (google oauth)")?;
    agy_accounts::valid_email(email).then(|| (antigravity_identity(email), email.to_owned()))
}

pub(super) fn antigravity_identity(email: &str) -> AccountIdentity {
    AccountIdentity::from_verified_parts(AccountProvider::Antigravity, &[email])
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
    let found = executable("bl")
        .or_else(|| executable("bailian"))
        .or_else(|| {
            [
                env::var_os("BAILIAN_SHARE_DIR").map(PathBuf::from),
                env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("bailian-cli")),
            ]
            .into_iter()
            .flatten()
            .filter(|root| root.is_absolute())
            .map(|root| root.join(format!("bin/bl{}", env::consts::EXE_SUFFIX)))
            .find(|path| path.is_file())
        })?;
    if cfg!(windows) {
        found.canonicalize().ok()
    } else {
        // What runs a script is beside its link, not beside the script.
        Some(found)
    }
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
    let home = env::var_os(HOME_VARIABLE).map(PathBuf::from);
    let npm = if cfg!(windows) {
        ".npm-global"
    } else {
        ".npm-global/bin"
    };
    env::split_paths(&path)
        .chain(app_data.map(|path| path.join("npm")))
        .chain(
            local
                .iter()
                .flat_map(|path| [path.join("npm"), path.join("pnpm")]),
        )
        .chain(
            home.iter()
                .flat_map(|path| [path.join(npm), path.join(".local/bin")]),
        )
        .filter(|dir| dir.is_absolute())
        .flat_map(ark_candidates)
        .find(|exe| exe.is_file())
}

fn ark_candidates(dir: PathBuf) -> [PathBuf; 4] {
    let (system, os, ending) = match env::consts::OS {
        "windows" => ("win32", "windows", ".exe"),
        "macos" => ("darwin", "darwin", ""),
        _ => ("linux", "linux", ""),
    };
    let (cpu, arch) = if cfg!(target_arch = "aarch64") {
        ("arm64", "arm64")
    } else {
        ("x64", "amd64")
    };
    let binary = format!("arkcli-{os}-{arch}{ending}");
    // npm keeps its packages beside the programs on Windows and in a folder next to theirs elsewhere.
    let packages = dir.join(if cfg!(windows) {
        "node_modules/@volcengine"
    } else {
        "../lib/node_modules/@volcengine"
    });
    let wrapper = packages.join("ark-cli");
    let native = format!("ark-cli-{system}-{cpu}/bin/{binary}");
    [
        dir.join(format!("arkcli{ending}")),
        wrapper.join("bin").join(binary),
        wrapper.join("node_modules/@volcengine").join(&native),
        packages.join(native),
    ]
}

/// Where the installers of these CLIs put them. An app that wasn't started from a shell doesn't
/// have all of them on its path.
const FOLDERS: &[&str] = if cfg!(windows) {
    &[".local/bin", ".grok/bin"]
} else {
    &[
        ".local/bin",
        ".grok/bin",
        ".npm-global/bin",
        ".bun/bin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
    ]
};

/// The folders of the search path, then the usual ones of the installers.
pub(in crate::windows) fn folders() -> impl Iterator<Item = PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let home = env::var_os(HOME_VARIABLE).map(PathBuf::from);
    let usual = home.map(|home| FOLDERS.iter().map(move |dir| home.join(dir)));
    let path: Vec<_> = env::split_paths(&path).collect();
    path.into_iter()
        .chain(usual.into_iter().flatten())
        .filter(|dir| dir.is_absolute())
}

pub(in crate::windows) fn executable(name: &str) -> Option<PathBuf> {
    let filename = format!("{name}{}", env::consts::EXE_SUFFIX);
    folders()
        .map(|dir| dir.join(&filename))
        .find(|path| path.is_file())
}

pub(in crate::windows) fn version(bytes: &[u8], name: &str) -> Option<(u32, u32, u32)> {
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
    command: Command,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    run_with(command, timeout, cancel, Run::Plain)
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::windows) enum Run {
    Plain,
    /// What the command writes to its error output is read too.
    WithErrors,
    /// Nothing that it started stays, also after a success.
    EndAll,
    /// Both of them, and what it wrote counts also when it ends with an error.
    Whole,
}

/// Where a CLI runs that needs no project. It can read settings from this folder and the ones
/// above, so on macOS and Linux it isn't the temporary folder, where every user can write.
fn resting_folder() -> io::Result<PathBuf> {
    if cfg!(windows) {
        return Ok(env::temp_dir());
    }
    let folder = crate::this_computer::folder().ok_or(io::ErrorKind::NotFound)?;
    let folder = folder.join("commands");
    own_folder(&folder)?;
    Ok(folder)
}

pub(in crate::windows) fn run_with(
    mut command: Command,
    timeout: Duration,
    cancel: &AtomicBool,
    run: Run,
) -> Result<Vec<u8>, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let (mut stdout, output) = io::pipe().map_err(|_| Error::Unavailable)?;
    let errors = matches!(run, Run::WithErrors | Run::Whole)
        .then(|| output.try_clone())
        .transpose();
    let errors = errors.map_err(|_| Error::Unavailable)?;
    if command.get_current_dir().is_none() {
        command.current_dir(resting_folder().map_err(|_| Error::Unavailable)?);
    }
    let mut child = in_background(&mut command)
        .env_remove(crate::hub::SECRET_ENV)
        .stdin(Stdio::null())
        .stderr(errors.map_or_else(Stdio::null, Stdio::from))
        .stdout(output)
        .spawn()
        .map_err(|_| Error::Unavailable)?;
    let job = child_job(&child);
    let result = (|| {
        let start = Instant::now();
        let mut output = Vec::new();
        let mut buffer = [0; 8192];
        while start.elapsed() < timeout && !cancel.load(Ordering::Relaxed) {
            let status = child.try_wait().map_err(|_| Error::Unavailable)?;
            // Only read bytes already in the pipe. A descendant holding stdout
            // open cannot keep this worker blocked after the command exits.
            let available = waiting(&stdout).map_err(|_| Error::Unavailable)?;
            if available != 0 {
                let count = available.min(buffer.len());
                if output.len() + count > OUTPUT_LIMIT {
                    return Err(Error::Invalid);
                }
                stdout
                    .read_exact(&mut buffer[..count])
                    .map_err(|_| Error::Unavailable)?;
                output.extend_from_slice(&buffer[..count]);
            } else if let Some(status) = status {
                return if status.success() || run == Run::Whole {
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
        Some(job) if result.is_ok() && !matches!(run, Run::EndAll | Run::Whole) => job.release(),
        job => drop(job),
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_cli_finds_the_program_that_opens_the_browser() {
        let mut find = command(Path::new("where.exe"), &[]).unwrap();
        let found = find.arg("rundll32").output().unwrap();
        assert!(found.status.success() && !found.stdout.is_empty());
    }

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
        let needed = if cfg!(windows) { "SYSTEMROOT" } else { "PATH" };
        assert!(plain.iter().any(|name| name == needed));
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
        if role == "complains" {
            eprintln!("fixture complaint");
            return;
        }
        if role == "fails" {
            eprintln!("fixture failure");
            std::process::exit(2);
        }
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

    /// Whether the child of a command ends with it.
    const ENDINGS: [(&str, &str, Run, bool); 4] = [
        ("late", "waits", Run::Plain, true),
        ("done", "leaves", Run::Plain, false),
        ("alone", "leaves", Run::EndAll, true),
        ("whole", "leaves", Run::Whole, true),
    ];

    #[cfg(unix)]
    #[test]
    fn a_timed_out_command_ends_its_children_and_a_finished_one_leaves_them() {
        use rustix::process::{Pid, Signal, kill_process, test_kill_process};

        let root = tempfile::tempdir().unwrap();
        for (name, role, run, ended) in ENDINGS {
            let file = root.path().join(name);
            let limit = Duration::from_secs(if role == "waits" { 3 } else { 10 });
            let result = run_with(fixture(role, &file), limit, &AtomicBool::new(false), run);
            assert_eq!(result.is_err(), role == "waits");
            let id = std::fs::read_to_string(&file).unwrap().parse().unwrap();
            let sleeper = Pid::from_raw(id).unwrap();
            let start = Instant::now();
            // The system takes a moment to clear an ended process away.
            while ended && test_kill_process(sleeper).is_ok() {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(10));
            }
            if !ended {
                kill_process(sleeper, Signal::KILL).unwrap();
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_timed_out_command_ends_its_children_and_a_finished_one_leaves_them() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        };

        let root = tempfile::tempdir().unwrap();
        for (name, role, run, ended) in ENDINGS {
            let file = root.path().join(name);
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
            let limit = Duration::from_secs(if role == "waits" { 3 } else { 10 });
            let result = run_with(fixture(role, &file), limit, &AtomicBool::new(false), run);
            assert_eq!(result.is_err(), role == "waits");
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
    fn antigravity_names_its_google_account_without_starting_a_sign_in() {
        let account = |help: &str, status: &str| {
            let mut asked = Vec::new();
            let account = antigravity_account_with(|args, _| {
                asked.push(args.join(" "));
                Some(if args[0] == "help" { help } else { status }.to_owned())
            });
            (account, asked)
        };
        let help = "Usage:\n  agy login [flags]\n\nFlags:\n  --status   Show the account\n";
        let (named, asked) = account(help, "Signed in as Ada@Example.com (Google OAuth).\r\n");
        // The key of Javis's app for the same account.
        let expected = AccountIdentity::from_verified_parts(
            AccountProvider::Antigravity,
            &["ada@example.com"],
        );
        assert_eq!(named, Some((expected, "ada@example.com".into())));
        assert_eq!(asked, ["help login", "login --status"]);
        for status in [
            "Not signed in.",
            "Signed in as ada@example.com (API key)",
            "Signed in as ada example@example.com (Google OAuth)",
            "Signed in as @example.com (Google OAuth)",
        ] {
            assert_eq!(account(help, status).0, None, "{status}");
        }
        for older in [
            "Usage: agy login",
            "Flags:\n  --status-file   Later, see --status",
        ] {
            let (named, asked) = account(older, "Signed in as ada@example.com (Google OAuth)");
            assert_eq!((named, asked.len()), (None, 1), "{older}");
        }
    }

    #[test]
    fn the_error_output_is_read_only_when_it_is_wanted() {
        for (run, wanted) in [(Run::WithErrors, true), (Run::Plain, false)] {
            let command = fixture("complains", Path::new(""));
            let cancel = AtomicBool::new(false);
            let output = run_with(command, Duration::from_secs(10), &cancel, run);
            let output = String::from_utf8(output.unwrap()).unwrap();
            assert!(output.contains("1 passed"), "{output}");
            assert_eq!(output.contains("fixture complaint"), wanted);
        }
        for run in [Run::Whole, Run::WithErrors] {
            let command = fixture("fails", Path::new(""));
            let output = run_with(
                command,
                Duration::from_secs(10),
                &AtomicBool::new(false),
                run,
            );
            let output = output.map(|text| String::from_utf8(text).unwrap());
            match run {
                Run::Whole => assert!(output.unwrap().contains("fixture failure")),
                _ => assert_eq!(output, Err(Error::CliFailed)),
            }
        }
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
