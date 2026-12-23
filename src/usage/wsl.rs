use std::fs::{self, DirEntry, Metadata};
use std::io::{self, ErrorKind, Read};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows_sys::w;

use super::{CREATE_NO_WINDOW, Tool};
use crate::transcripts::ordinary;

use snapshots::{Guard, Home, LIMITS};
// The Collection settings panel will call this.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod detection;
mod merge;
mod minimax;
mod reports;
mod snapshots;
mod sources;
#[cfg(test)]
mod tests;
pub(super) use reports::add_copies;
pub(super) use sources::folder_client;

const DISCOVERY_TTL: Duration = Duration::from_secs(30);
/// How often databases are copied again. Javis reads WSL at the same interval.
const COPY_INTERVAL: Duration = Duration::from_secs(300);
const STAGING: &str = "wsl-staging";
const LIST_TIMEOUT: Duration = Duration::from_secs(5);
const LIST_LIMIT: u64 = 16_384;
const MAX_DISTROS: usize = 24;
const MAX_HOMES: usize = 32;
const MAX_SENPI_PROJECTS: usize = 128;

/// Session folders the scanner reads in place.
const FILE_ROOTS: &[(Tool, &str)] = &[
    (Tool::Codex, ".codex/sessions"),
    (Tool::Codex, ".codex/archived_sessions"),
    (Tool::Claude, ".claude/projects"),
    (Tool::Claude, ".claude/transcripts"),
    (Tool::Kimi, ".kimi/sessions"),
    (Tool::Kimi, ".kimi-code/sessions"),
    (Tool::Qwen, ".qwen/projects"),
    (Tool::Grok, ".grok"),
    (Tool::Gemini, ".gemini/tmp"),
    (
        Tool::Kilo,
        ".config/Code/User/globalStorage/kilocode.kilo-code/tasks",
    ),
    (
        Tool::Kilo,
        ".vscode-server/data/User/globalStorage/kilocode.kilo-code/tasks",
    ),
    (
        Tool::Kilo,
        "Library/Application Support/Code/User/globalStorage/kilocode.kilo-code/tasks",
    ),
    (
        Tool::Kilo,
        "AppData/Roaming/Code/User/globalStorage/kilocode.kilo-code/tasks",
    ),
    (
        Tool::Cline,
        ".config/Code/User/globalStorage/saoudrizwan.claude-dev/tasks",
    ),
    (
        Tool::Cline,
        ".vscode-server/data/User/globalStorage/saoudrizwan.claude-dev/tasks",
    ),
    (Tool::Pi, ".pi/agent/sessions"),
    (Tool::Omp, ".omp/agent/sessions"),
    (Tool::Senpi, ".omo/agent/sessions"),
    (Tool::Senpi, ".omo/memory"),
    (Tool::Senpi, ".senpi/agent/sessions"),
    (Tool::Senpi, ".omo/senpi-task/children"),
    (Tool::CommandCode, ".commandcode/projects"),
    (Tool::Dsh, ".dsh/sessions"),
    (Tool::Droid, ".factory/sessions"),
    (Tool::Muse, ".local/share/muse/sessions"),
    (Tool::CodeBuddy, ".codebuddy/projects"),
    (Tool::Proma, ".proma/agent-sessions"),
    (Tool::Proma, ".proma/sdk-config/sessions"),
    (Tool::Proma, ".proma/sdk-config/projects"),
    (Tool::Proma, ".proma-dev/agent-sessions"),
    (Tool::Proma, ".proma-dev/sdk-config/sessions"),
    (Tool::Proma, ".proma-dev/sdk-config/projects"),
    (Tool::LmStudio, ".lmstudio/server-logs"),
    (Tool::Fx, ".fx/sessions"),
    (Tool::Mistral, ".vibe/logs/session"),
    (Tool::PrimeAgent, ".prime/agent/sessions"),
    (Tool::PrimeAgent, ".prime/agent/session-artifacts"),
    (Tool::Qoder, ".qoder/projects"),
    (Tool::QoderCn, ".qoder-cn/projects"),
    (Tool::Jcode, ".jcode/sessions"),
    (Tool::Junie, ".junie/sessions"),
    (Tool::OpenCodeReview, ".opencodereview/sessions"),
];

/// Session folders the scanner reads from a copy. The originals only supply titles.
const COPIED_ROOTS: &[(Tool, &str)] = &[
    (Tool::OpenCode, ".local/share/opencode/storage/message"),
    (Tool::OpenClaw, ".openclaw/agents"),
    (Tool::OpenClaw, ".clawdbot/agents"),
    (Tool::OpenClaw, ".moltbot/agents"),
    (Tool::OpenClaw, ".moldbot/agents"),
    (Tool::Copilot, ".copilot/otel"),
    (Tool::Amp, ".local/share/amp/threads"),
    (Tool::Zcode, ".zcode/projects"),
    (Tool::Kiro, ".kiro/sessions"),
    (Tool::WorkBuddy, ".workbuddy/projects"),
    (Tool::WorkBuddy, ".workbuddy-ai/projects"),
];

#[derive(Default)]
pub(crate) struct Sources {
    state: Mutex<State>,
    /// Folders that stand in for running distributions.
    #[cfg(test)]
    fixture: Mutex<Option<Vec<Mount>>>,
}

/// A running distribution and the network folder that reads it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Mount {
    name: String,
    path: PathBuf,
}

#[derive(Default)]
struct State {
    /// Unset until the first read and after a manual refresh, which reads everything.
    read_at: Option<Instant>,
    copied_at: Option<Instant>,
    mounts: Vec<Mount>,
    homes: Vec<Home>,
    roots: Roots,
}

#[derive(Clone, Default)]
pub(super) struct Roots {
    /// Folders the main scan reads in place.
    in_place: Vec<(Tool, PathBuf)>,
    /// Original folders of copied sessions.
    titles: Vec<(Tool, PathBuf)>,
    copies: Vec<reports::Copy>,
    minimax: Option<Arc<minimax::Projection>>,
}

impl Roots {
    pub(super) fn scan_paths(&self) -> impl Iterator<Item = (Tool, PathBuf)> + '_ {
        let minimax = self
            .minimax
            .iter()
            .map(|stage| (Tool::Mcode, stage.path().to_owned()));
        self.in_place.iter().cloned().chain(minimax)
    }

    pub(super) fn title_roots(self) -> impl Iterator<Item = (Tool, PathBuf)> {
        self.in_place.into_iter().chain(self.titles)
    }
}

impl Sources {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn running(&self) -> Vec<Mount> {
        #[cfg(test)]
        if let Some(mounts) = &*self.fixture.lock().unwrap() {
            return mounts.clone();
        }
        running_distros()
            .into_iter()
            .map(|name| Mount {
                path: PathBuf::from(format!(r"\\wsl$\{name}")),
                name,
            })
            .collect()
    }

    pub(super) fn read(&self, cache: &Path, cancelled: &impl Fn() -> bool) -> Roots {
        let mut state = self.lock();
        let state = &mut *state;
        // Recheck the running set before reusing any UNC path. A cached path
        // can outlive its distribution even within the discovery interval.
        let mounts = self.running();
        if cancelled() {
            return Roots::default();
        }
        let recent = |at: Option<Instant>, age| at.is_some_and(|at| at.elapsed() < age);
        let same = state.mounts == mounts;
        if same && recent(state.read_at, DISCOVERY_TTL) {
            let mut roots = state.roots.clone();
            roots
                .in_place
                .retain(|(tool, path)| cached_root_available(*tool, path));
            return roots;
        }
        let copy = !same || state.read_at.is_none() || !recent(state.copied_at, COPY_INTERVAL);
        let mut previous = std::mem::take(&mut state.homes);
        let mut roots = Roots::default();
        let mut profiles = Vec::new();
        let mut read = Vec::new();
        for mount in &mounts {
            let running = || self.running().contains(mount);
            let guard = Guard::new(cancelled, &running);
            let first = state.homes.len();
            let finished = (|| {
                guard.check()?;
                let mut found = Roots::default();
                let mut sessions = Vec::new();
                for path in homes(mount.path.clone()) {
                    guard.check()?;
                    let old = previous.iter().position(|home| home.path == path);
                    let mut home = match old {
                        Some(old) => previous.swap_remove(old),
                        None => Home::new(path),
                    };
                    let copied = if copy {
                        home.refresh(cache, &LIMITS, &guard)
                    } else {
                        Ok(())
                    };
                    // An interrupted home keeps what it has copied so far.
                    state.homes.push(home);
                    copied?;
                    let home = &state.homes[state.homes.len() - 1];
                    let (titles, in_place) = file_roots(&home.path, FILE_ROOTS)
                        .partition(|&(tool, _)| tool == Tool::Claude && home.copies(tool));
                    found.in_place.extend::<Vec<_>>(in_place);
                    found.titles.extend::<Vec<_>>(titles);
                    found.in_place.extend(senpi_project_children(&home.path));
                    found.titles.extend(file_roots(&home.path, COPIED_ROOTS));
                    sessions.extend(minimax::profiles(&home.path, cancelled));
                    if let Some(snapshot) = &home.current {
                        found.copies.push(reports::Copy {
                            snapshot: snapshot.clone(),
                            reports: home.reports.clone(),
                        });
                    }
                }
                // The scanner opens these folders next.
                guard.check()?;
                Ok::<_, snapshots::Halted>((found, sessions))
            })();
            if cancelled() {
                state.homes.append(&mut previous);
                return Roots::default();
            }
            let Ok((found, sessions)) = finished else {
                // This distribution stopped, so nothing of it is used or opened again.
                state.homes.truncate(first);
                continue;
            };
            roots.in_place.extend(found.in_place);
            roots.titles.extend(found.titles);
            roots.copies.extend(found.copies);
            profiles.extend(sessions);
            read.push(mount.clone());
        }
        let running = || {
            let running = self.running();
            read.iter().all(|mount| running.contains(mount))
        };
        let guard = Guard::new(cancelled, &running);
        if !profiles.is_empty() && guard.check().is_ok() {
            let old = state.roots.minimax.take();
            roots.minimax = minimax::stage(cache, &profiles, old, &|| guard.tick().is_err());
        }
        if cancelled() {
            return Roots::default();
        }
        let now = Instant::now();
        state.read_at = Some(now);
        if copy {
            state.copied_at = Some(now);
        }
        state.mounts = read;
        state.roots = roots.clone();
        roots
    }

    /// The distributions, homes and folders of the last read, unless one is under way.
    fn current(&self) -> Option<(Vec<Mount>, Vec<PathBuf>, Roots)> {
        let state = self.state.try_lock().ok()?;
        let homes = state.homes.iter().map(|home| home.path.clone()).collect();
        state.read_at?;
        Some((state.mounts.clone(), homes, state.roots.clone()))
    }

    pub(super) fn invalidate(&self) {
        let mut state = self.lock();
        state.read_at = None;
        for home in &state.homes {
            home.reports.retry();
        }
    }

    /// What the totals are missing, if anything.
    pub(super) fn notice(&self) -> Option<String> {
        let state = self.lock();
        let mut tools: Vec<_> = state
            .homes
            .iter()
            .flat_map(|home| &home.left_out)
            .map(|tool| tool.name())
            .collect();
        tools.sort_unstable();
        tools.dedup();
        if !tools.is_empty() {
            let tools = tools.join(", ");
            return Some(format!(
                "Too large to copy from WSL, so not counted: {tools}."
            ));
        }
        state
            .homes
            .iter()
            .any(|home| home.reports.missing())
            .then(|| "Could not read some WSL usage, so totals may be low.".to_owned())
    }
}

/// Removes copies a crashed run left behind. Only the files and folders staging creates
/// are named or marked, so anything else stays in place.
pub(super) fn clean_leftovers(cache: &Path) {
    let staging = &cache.join(STAGING);
    if !safe_ancestors(staging) {
        return;
    }
    let own = std::process::id().to_string();
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    for folder in child_directories(staging.read_dir().into_iter().flatten(), usize::MAX) {
        let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if let Some(name) = name.strip_prefix(minimax::PREFIX) {
            let (process, suffix) = name.split_once('-').unwrap_or(("0", name));
            if number(process)
                && process != own
                && suffix.len() == 6
                && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                minimax::clean(&folder);
            }
        } else if name.starts_with(snapshots::PREFIX) {
            snapshots::clean(folder);
        } else if let Some((process, stage)) = name.split_once('-')
            && number(process)
            && number(stage)
            && process != own
        {
            snapshots::clean_numbered(&folder);
        }
    }
}

fn running_distros() -> Vec<String> {
    list_distros(&["--list", "--running", "--quiet"])
}

/// Lists distributions without starting any of them.
fn list_distros(arguments: &[&str]) -> Vec<String> {
    if !installed() {
        return Vec::new();
    }
    let Some(exe) =
        std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("System32/wsl.exe"))
    else {
        return Vec::new();
    };
    if !exe.is_absolute() {
        return Vec::new();
    }
    let Ok(mut child) = Command::new(exe)
        .args(arguments)
        .env("WSL_UTF8", "1")
        .env_remove(crate::hub::SECRET_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    else {
        return Vec::new();
    };
    let mut stdout = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(LIST_LIMIT + 1);
    let (send, recv) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.read_to_end(&mut bytes).map(|_| bytes);
        let _ = send.send(result);
    });
    let end = Instant::now() + LIST_TIMEOUT;
    let mut bytes = recv.recv_timeout(LIST_TIMEOUT).ok().and_then(Result::ok);
    let mut success = false;
    while bytes.is_some() && Instant::now() < end {
        match child.try_wait() {
            Ok(Some(status)) => {
                success = status.success();
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(_) => break,
        }
    }
    if !success {
        let _ = child.kill();
        let _ = child.wait();
        bytes = None;
    }
    bytes
        .filter(|bytes| bytes.len() as u64 <= LIST_LIMIT)
        .map_or_else(Vec::new, |bytes| parse_distros(&bytes))
}

fn installed() -> bool {
    let mut registry = null_mut();
    // The registry check keeps the system's install stub out of the collection path.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Lxss"),
            0,
            KEY_READ,
            &mut registry,
        )
    } == 0;
    if opened {
        unsafe { RegCloseKey(registry) };
    }
    opened
}

fn parse_distros(bytes: &[u8]) -> Vec<String> {
    let decoded = if bytes.starts_with(&[0xff, 0xfe]) || bytes.contains(&0) {
        if !bytes.len().is_multiple_of(2) {
            return Vec::new();
        }
        let utf16 = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        String::from_utf16(&utf16)
    } else {
        return std::str::from_utf8(bytes)
            .map(distinct_distros)
            .unwrap_or_default();
    };
    decoded.as_deref().map(distinct_distros).unwrap_or_default()
}

fn distinct_distros(text: &str) -> Vec<String> {
    let mut names = Vec::<String>::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let name = line.trim();
        if component(name)
            && !matches!(
                name.to_ascii_lowercase().as_str(),
                "docker-desktop" | "docker-desktop-data"
            )
            && !names.iter().any(|old| old.eq_ignore_ascii_case(name))
        {
            names.push(name.to_owned());
            if names.len() == MAX_DISTROS {
                break;
            }
        }
    }
    names.sort_unstable_by_key(|name| name.to_ascii_lowercase());
    names
}

fn component(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && !text.ends_with('.')
        && !text
            .chars()
            .any(|c| c.is_control() || "\\/:?*\"<>|,".contains(c))
}

fn safe_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir() && ordinary(&metadata))
}

fn safe_ancestors(path: &Path) -> bool {
    let mut part = PathBuf::new();
    for segment in path.components() {
        part.push(segment.as_os_str());
        if matches!(segment, Component::Normal(_)) && !safe_dir(&part) {
            return false;
        }
    }
    true
}

fn distribution_name(path: &Path) -> Option<&str> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (server, distribution) = match prefix.kind() {
        Prefix::UNC(server, distribution) | Prefix::VerbatimUNC(server, distribution) => {
            (server, distribution)
        }
        _ => return None,
    };
    let server = server.to_str()?;
    (server.eq_ignore_ascii_case("wsl$") || server.eq_ignore_ascii_case("wsl.localhost"))
        .then(|| distribution.to_str())
        .flatten()
}

pub(crate) fn path_is_available(path: &Path) -> bool {
    distribution_name(path).is_none_or(|requested| {
        running_distros()
            .iter()
            .any(|current| current.eq_ignore_ascii_case(requested))
    })
}

fn child_directories<I: Iterator<Item = io::Result<DirEntry>>>(
    entries: I,
    max_entries: usize,
) -> impl Iterator<Item = PathBuf> + use<I> {
    entries
        .take(max_entries)
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(component))
        .map(|entry| entry.path())
        .filter(|path| safe_dir(path))
}

fn homes(mount: PathBuf) -> impl Iterator<Item = PathBuf> {
    let root = mount.join("home");
    let users = safe_dir(&root)
        .then(|| child_directories(root.read_dir().into_iter().flatten(), usize::MAX))
        .into_iter()
        .flatten()
        .take(MAX_HOMES);
    users.chain(
        [mount.join("root")]
            .into_iter()
            .filter(|path| safe_dir(path)),
    )
}

/// Finds the folders below `home` that match `pattern`, where `*` is any folder name.
/// Redirected folders are rejected before anything in them is read, including a Linux
/// home which symlinks its configuration onto the Windows filesystem.
fn safe_folders(home: &Path, pattern: &str, entries: &mut usize) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.split('/') {
        let mut next = Vec::new();
        for folder in found {
            if part != "*" {
                next.push(folder.join(part));
                continue;
            }
            for entry in fs::read_dir(home.join(&folder)).into_iter().flatten() {
                if *entries == 0 {
                    break;
                }
                *entries -= 1;
                next.extend(entry.ok().map(|entry| folder.join(entry.file_name())));
            }
        }
        next.retain(|folder| safe_dir(&home.join(folder)));
        found = next;
    }
    found
}

fn safe_folder(home: &Path, path: &str) -> Option<PathBuf> {
    let folder = safe_folders(home, path, &mut 0).pop()?;
    Some(home.join(folder))
}

fn file_roots(
    home: &Path,
    roots: &'static [(Tool, &'static str)],
) -> impl Iterator<Item = (Tool, PathBuf)> {
    roots.iter().filter_map(move |&(tool, path)| {
        let folder = safe_folder(home, path)?;
        if tool == Tool::Grok {
            return grok_sessions(&folder).map(|sessions| (tool, sessions));
        }
        Some((tool, folder))
    })
}

fn senpi_project_children(home: &Path) -> impl Iterator<Item = (Tool, PathBuf)> + use<> {
    let projects = home.join(".omo/agent/projects");
    safe_ancestors(&projects)
        .then(|| {
            child_directories(
                projects.read_dir().into_iter().flatten(),
                MAX_SENPI_PROJECTS,
            )
        })
        .into_iter()
        .flatten()
        .filter_map(|project| {
            let tasks = project.join("senpi-task");
            let children = tasks.join("children");
            (safe_dir(&tasks) && safe_dir(&children)).then_some((Tool::Senpi, children))
        })
}

fn cached_root_available(tool: Tool, path: &Path) -> bool {
    if tool == Tool::Grok {
        return path
            .parent()
            .is_some_and(|root| safe_ancestors(root) && grok_sessions(root).is_some());
    }
    safe_ancestors(path)
}

fn grok_sessions(root: &Path) -> Option<PathBuf> {
    let sessions = root.join("sessions");
    let legacy = ordinary_if_present(&sessions, Metadata::is_dir)?;
    let logs = root.join("logs");
    let unified = ordinary_if_present(&logs, Metadata::is_dir)?
        && ordinary_if_present(&logs.join("unified.jsonl"), Metadata::is_file)?;

    // Tokscale derives the unified log as a sibling of the sessions directory,
    // even when the legacy directory was never created.
    (legacy || unified).then_some(sessions)
}

fn ordinary_if_present(path: &Path, kind: impl FnOnce(&Metadata) -> bool) -> Option<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if kind(&metadata) && ordinary(&metadata) => Some(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Some(false),
        _ => None,
    }
}
