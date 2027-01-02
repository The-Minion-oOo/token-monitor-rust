use super::listing;
use rustix::fs::OFlags;
use rustix::process::{Pid, Signal, kill_process_group};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, PipeReader};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::SystemTime;

/// Starts a command without a window. Its children stay together in a group of their own.
pub(crate) fn in_background(command: &mut Command) -> &mut Command {
    command.process_group(0);
    // macOS has no such signal. A command outlives a crashed app there until it is done.
    #[cfg(target_os = "linux")]
    // The closure only makes one system call, which is safe between fork and exec.
    unsafe {
        command.pre_exec(|| {
            Ok(rustix::process::set_parent_process_death_signal(Some(
                Signal::KILL,
            ))?)
        });
    }
    command
}

/// Owns a command that runs in the background and everything it starts. Dropping it ends them all.
pub(crate) struct ChildJob(Pid);

pub(crate) fn child_job(child: &Child) -> Option<ChildJob> {
    Some(ChildJob(Pid::from_child(child)))
}

impl ChildJob {
    /// Lets anything a finished command left running, such as a shared service, continue.
    pub(crate) fn release(self) {
        std::mem::forget(self);
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        // The group keeps its number for as long as one of its processes runs.
        let _ended = kill_process_group(self.0, Signal::KILL);
        // macOS misses a process that is just being started, which then holds on to the output.
        // With what started it gone, nothing new comes, so this ends it.
        #[cfg(target_os = "macos")]
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(2));
            if kill_process_group(self.0, Signal::KILL).is_err() {
                break;
            }
        }
    }
}

/// Starts a command whose children stay in its group.
pub(crate) async fn spawn_in_job(
    mut command: tokio::process::Command,
) -> Option<(tokio::process::Child, ChildJob)> {
    in_background(command.as_std_mut());
    let child = command.spawn().ok()?;
    let group = Pid::from_raw(child.id()?.try_into().ok()?)?;
    Some((child, ChildJob(group)))
}

/// How many bytes can be read from a pipe without waiting. None are left once it is closed.
pub(crate) fn waiting(pipe: &PipeReader) -> io::Result<usize> {
    Ok(rustix::io::ioctl_fionread(pipe)? as usize)
}

/// Whether a path is the file or folder itself and not a link to one.
pub(crate) fn ordinary(meta: &Metadata) -> bool {
    !meta.is_symlink()
}

/// Opens a file for reading, but not through a link.
pub(crate) fn open_ordinary(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32)
        .open(path)
}

/// Whether an open file is still the one at this path, with no link on the way.
pub(crate) fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    let (open, found) = (file.metadata()?, fs::symlink_metadata(path)?);
    Ok((open.dev(), open.ino()) == (found.dev(), found.ino()) && path.canonicalize()? == path)
}

/// Creates or opens a file that no other copy of the app can open while this one has it.
pub(crate) fn open_alone(path: &Path) -> io::Result<File> {
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()?;
    Ok(file)
}

/// Tells the versions of a file apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    file: (u64, u64),
    size: u64,
    pub(crate) modified: SystemTime,
    changed: (i64, i64),
}

impl FileStamp {
    pub(crate) fn read(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            file: (meta.dev(), meta.ino()),
            size: meta.len(),
            modified: meta.modified()?,
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

/// The hash that a WebSocket answers a key with.
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    use sha1::Digest;
    sha1::Sha1::digest(data).into()
}

/// The exact path as numbers, for keys that must not mix up two paths.
pub(crate) fn path_units(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

/// An absolute path without `.` and `..`, as Windows writes it. The path doesn't have to exist, and
/// links stay as they are.
pub(crate) fn absolute(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let mut plain = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        if part == Component::ParentDir {
            plain.pop();
        } else {
            plain.push(part);
        }
    }
    Ok(plain)
}

/// Whether a folder of this computer exists. `None` when the path isn't a folder. A link above it
/// is fine, because some systems keep the home folders behind one.
pub(crate) fn local_directory(path: &Path) -> Option<bool> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    match fs::metadata(path) {
        Ok(info) => info.is_dir().then_some(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Whether a path leads to the folder that the system resolved it to, as far as that matters.
pub(crate) fn same_directory(expected: &Path, _resolved: &Path) -> bool {
    expected.is_absolute()
}

const MACOS: bool = cfg!(target_os = "macos");
const LIBRARY: &str = "Library/Application Support";
/// Where apps keep their settings below a home folder.
pub(crate) const ROAMING_FOLDER: &str = if MACOS { LIBRARY } else { ".config" };
/// Where apps keep their data below a home folder.
pub(crate) const LOCAL_FOLDER: &str = if MACOS { LIBRARY } else { ".local/share" };
/// The variables that can name these two folders on Linux.
pub(crate) const ROAMING_VARIABLE: &str = "XDG_CONFIG_HOME";
pub(crate) const LOCAL_VARIABLE: &str = "XDG_DATA_HOME";

pub(crate) fn user_home() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| home.is_absolute())
}

/// The home folder of the user that runs this, whatever `HOME` says.
#[cfg(target_os = "linux")]
pub(crate) fn own_home() -> Option<PathBuf> {
    let users = std::fs::read_to_string("/etc/passwd").ok()?;
    let own = rustix::process::getuid().as_raw().to_string();
    let user = users.lines().find_map(|line| {
        let mut fields = line.split(':').skip(2);
        (fields.next() == Some(&own)).then(|| fields.nth(2))?
    });
    // A user from a directory service isn't in the file.
    let home = user.map_or_else(user_home, |home| Some(home.into()));
    home.filter(|home| home.is_absolute())
}

#[cfg(target_os = "macos")]
pub(crate) fn own_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};

    let mut user = std::mem::MaybeUninit::<libc::passwd>::zeroed();
    let mut found = std::ptr::null_mut();
    let mut text = [0; 4096];
    // The user points into the text, which both live until the folder is copied.
    let home = unsafe {
        let own = rustix::process::getuid().as_raw();
        let failed = libc::getpwuid_r(
            own,
            user.as_mut_ptr(),
            text.as_mut_ptr(),
            text.len(),
            &mut found,
        );
        if failed != 0 || found.is_null() || (*found).pw_dir.is_null() {
            return user_home();
        }
        CStr::from_ptr((*found).pw_dir).to_bytes().to_vec()
    };
    Some(PathBuf::from(OsStr::from_bytes(&home))).filter(|home| home.is_absolute())
}

/// The variable with the home folder of the user.
pub(crate) const HOME_VARIABLE: &str = "HOME";

/// The folder where the apps of this user keep their settings.
pub(crate) fn roaming_app_data() -> Option<PathBuf> {
    app_folder(ROAMING_VARIABLE, ROAMING_FOLDER)
}

/// The folder where the apps of this user keep their data.
pub(crate) fn local_app_data() -> Option<PathBuf> {
    app_folder(LOCAL_VARIABLE, LOCAL_FOLDER)
}

fn app_folder(variable: &str, usual: &str) -> Option<PathBuf> {
    let set = std::env::var_os(variable).map(PathBuf::from);
    set.filter(|path| !MACOS && path.is_absolute())
        .or_else(|| Some(user_home()?.join(usual)))
}

/// The name that Claude Code gives to this system and its process numbers.
#[cfg(target_os = "linux")]
pub(crate) fn process_domain() -> Option<String> {
    let machine = fs::read_to_string("/etc/machine-id").ok()?;
    let machine = Some(machine.trim()).filter(|id| !id.is_empty())?;
    let namespace = fs::read_link("/proc/self/ns/pid").ok()?;
    Some(format!("linux:{machine}:{}", namespace.to_str()?))
}

#[cfg(target_os = "macos")]
pub(crate) fn process_domain() -> Option<String> {
    Some("darwin".into())
}

/// When a process started, or nothing if it doesn't run. Linux counts clock ticks since it
/// started, and macOS milliseconds since 1970.
#[cfg(target_os = "linux")]
pub(crate) fn process_start(pid: u32) -> Option<i64> {
    listing::start_ticks(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// The same in milliseconds since 1970. The clock that Linux shows to programs has 100 ticks a
/// second.
#[cfg(target_os = "linux")]
pub(crate) fn process_started_ms(pid: u32) -> Option<i64> {
    let ticks = process_start(pid)?;
    let system = fs::read_to_string("/proc/stat").unwrap_or_default();
    let mut lines = system.lines();
    let boot = lines.find_map(|line| line.strip_prefix("btime ")?.trim().parse::<i64>().ok());
    Some(boot.unwrap_or_default() * 1000 + ticks * 10)
}

#[cfg(target_os = "macos")]
pub(crate) fn process_start(pid: u32) -> Option<i64> {
    let line = ps(&["-p", &pid.to_string(), "-o", "stat=,lstart="])?;
    super::recorded_start(&listing::printed_start(&line)?)
}

/// Reads a start that Claude Code wrote down, in clock ticks.
#[cfg(target_os = "linux")]
pub(crate) fn recorded_start(value: &str) -> Option<i64> {
    value.parse().ok()
}

/// The words in the command lines of the processes that run this program.
pub(crate) fn command_lines(program: &str) -> Option<Vec<Vec<String>>> {
    Some(listing::command_lines(&ps(&["-axo", "args="])?, program))
}

fn ps(arguments: &[&str]) -> Option<String> {
    let output = Command::new("ps")
        .args(arguments)
        .envs([("LC_ALL", "C"), ("TZ", "UTC")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, Instant};

    #[test]
    fn a_dropped_job_ends_what_the_command_started_too() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 60 & echo started; exit"]);
        let mut child = in_background(&mut command)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let job = child_job(&child);
        let mut output = child.stdout.take().unwrap();
        child.wait().unwrap();
        // The sleeping process keeps the pipe open until it ends.
        let start = Instant::now();
        drop(job);
        let mut text = String::new();
        output.read_to_string(&mut text).unwrap();
        assert_eq!(text, "started\n");
        assert!(start.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn an_absolute_path_has_no_steps_back() {
        for (path, plain) in [
            ("/repo/.git/worktrees/tree/../..", "/repo/.git"),
            ("/home/./me/../app/", "/home/app"),
            ("/../app", "/app"),
        ] {
            assert_eq!(absolute(path).unwrap(), Path::new(plain));
        }
        let here = std::env::current_dir().unwrap();
        assert_eq!(absolute("one/../two").unwrap(), here.join("two"));
    }

    #[test]
    fn a_link_is_neither_opened_nor_taken_for_the_file() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let [folder, alias] = ["folder", "alias"].map(|name| root.join(name));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("log"), "generated").unwrap();
        symlink(&folder, &alias).unwrap();
        symlink(folder.join("log"), folder.join("link")).unwrap();
        assert!(open_ordinary(&folder.join("link")).is_err());
        assert!(!ordinary(
            &fs::symlink_metadata(folder.join("link")).unwrap()
        ));
        let file = open_ordinary(&alias.join("log")).unwrap();
        assert!(!is_at(&file, &alias.join("log")).unwrap());
        assert!(is_at(&file, &folder.join("log")).unwrap());
        // Another file took the place of the open one.
        fs::write(folder.join("new"), "generated").unwrap();
        fs::rename(folder.join("new"), folder.join("log")).unwrap();
        assert!(!is_at(&file, &folder.join("log")).unwrap());

        assert_eq!(local_directory(&alias), Some(true));
        assert_eq!(local_directory(&folder.join("none")), Some(false));
        assert_eq!(local_directory(&folder.join("log")), None);
        assert_eq!(local_directory(Path::new("folder")), None);
    }

    #[test]
    fn only_one_opens_a_file_alone() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("lock");
        let first = open_alone(&path).unwrap();
        assert!(open_alone(&path).is_err());
        drop(first);
        // A program that another test starts right now has the file too until it runs.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while open_alone(&path).is_err() {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn a_running_process_has_a_start_and_its_command_line() {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let start = process_start(child.id());
        let listed = command_lines("sleep").unwrap();
        child.kill().unwrap();
        // It stays in the list without a start until it is waited for.
        let ended = process_start(child.id());
        child.wait().unwrap();
        assert!(start.is_some());
        assert!(listed.contains(&vec!["sleep".to_owned(), "60".to_owned()]));
        assert!(ended.is_none() || ended == start);
        assert_eq!(process_start(child.id()), None);
        assert!(process_domain().is_none_or(|name| !name.is_empty()));
    }
}
