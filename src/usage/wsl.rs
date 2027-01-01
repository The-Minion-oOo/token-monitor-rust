use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::fs::{self, DirEntry, Metadata};
use std::io::{self, ErrorKind, Read};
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

use super::Tool;
use crate::history::Claim;
use crate::platform::{in_background, local_directory};
use crate::transcripts::ordinary;

use snapshots::{Guard, Halted, Home, LIMITS, Snapshot};
pub(crate) mod detection;
mod merge;
mod minimax;
mod reports;
mod snapshots;
mod sources;
#[cfg(test)]
pub(super) mod tests;
pub(super) use merge::merge as merge_scanner_reports;
#[cfg(windows)]
pub(super) use merge::same_report;
pub(super) use reports::add_homes;
pub(super) use sources::folder_client;

const DISCOVERY_TTL: Duration = Duration::from_secs(30);
/// How often databases are copied again. Javis reads WSL at the same interval.
const COPY_INTERVAL: Duration = Duration::from_secs(300);
/// How long homes are scanned on their own after one of them held up all usage.
const APART: Duration = Duration::from_secs(3600);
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
    (Tool::Raven, ".raven/telemetry"),
    (Tool::Augment, ".augment/sessions"),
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
    /// The copied homes of the last read. A read holds the state for as long as it takes and
    /// lets Home look for titles meanwhile, on the same thread.
    copied: Mutex<Vec<(PathBuf, Arc<Snapshot>)>>,
    /// Folders that stand in for running distributions.
    #[cfg(test)]
    fixture: Mutex<Option<Result<Vec<Mount>, NoAnswer>>>,
    /// How often WSL was asked for them.
    #[cfg(test)]
    listings: std::sync::atomic::AtomicUsize,
    /// A shorter time limit of every scan.
    #[cfg(test)]
    pub(super) time_limit: Mutex<Option<Duration>>,
}

/// WSL failed or took too long to list its distributions.
#[derive(Clone, Copy, Debug)]
struct NoAnswer;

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
    no_answer: bool,
    apart_since: Option<Instant>,
    /// Counts the passes that read the homes again.
    pass: u64,
}

#[derive(Clone, Default)]
pub(super) struct Roots {
    /// Folders the main scan reads in place.
    in_place: Vec<(Tool, PathBuf)>,
    /// Original folders of copied sessions.
    titles: Vec<(Tool, PathBuf)>,
    copies: Vec<reports::Copy>,
    /// The homes of the folders in place.
    homes: Vec<reports::Logs>,
    /// Whether the homes are scanned one by one instead of with the main scan.
    apart: bool,
    minimax: Option<Arc<minimax::Projection>>,
}

impl Roots {
    /// Whether more than one scan makes the report, or could have to.
    pub(super) fn has_homes(&self) -> bool {
        !self.copies.is_empty() || !self.homes.is_empty()
    }

    /// Whether the main scan reads folders of a home that could hold it up.
    pub(super) fn joined(&self) -> bool {
        !self.apart && !self.homes.is_empty()
    }

    pub(super) fn scan_paths(&self) -> impl Iterator<Item = (Tool, PathBuf)> + '_ {
        let minimax = self
            .minimax
            .iter()
            .map(|stage| (Tool::Mcode, stage.path().to_owned()));
        let in_place = self.in_place.iter().filter(|_| !self.apart);
        in_place.cloned().chain(minimax)
    }

    pub(super) fn agent_copies(
        &self,
        clients: &[crate::scanner_report::ScannerClient],
    ) -> Vec<(PathBuf, String)> {
        self.copies
            .iter()
            .filter_map(|copy| {
                let clients = clients
                    .iter()
                    .filter(|client| copy.snapshot.tools.contains(&client.tool))
                    .map(|client| client.id)
                    .collect::<Vec<_>>()
                    .join(",");
                (!clients.is_empty()).then(|| (copy.snapshot.path().to_path_buf(), clients))
            })
            .collect()
    }

    pub(super) fn title_roots(self) -> impl Iterator<Item = (Tool, PathBuf)> {
        self.in_place.into_iter().chain(self.titles)
    }
}

impl Sources {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn copied(&self) -> MutexGuard<'_, Vec<(PathBuf, Arc<Snapshot>)>> {
        self.copied
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn running(&self) -> Result<Vec<Mount>, NoAnswer> {
        #[cfg(test)]
        if let Some(mounts) = &*self.fixture.lock().unwrap() {
            self.listings
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return mounts.clone();
        }
        let mounts = running_distros()?.into_iter().map(|name| Mount {
            path: PathBuf::from(format!(r"\\wsl$\{name}")),
            name,
        });
        Ok(mounts.collect())
    }

    /// A title lookup only reads a staged database. It never opens a WSL network path.
    pub(crate) fn with_title_databases(
        &self,
        wanted: impl Fn(Tool) -> bool,
        cancelled: &impl Fn() -> bool,
        mut read: impl FnMut(Tool, &Path),
    ) {
        let copied = self.copied().clone();
        for (home, snapshot) in copied {
            let paths = snapshot.title_databases().filter(|(tool, _)| wanted(*tool));
            for (tool, path) in paths {
                if cancelled() {
                    return;
                }
                let Ok(running) = self.running() else { return };
                if !running.iter().any(|mount| home.starts_with(&mount.path)) {
                    break;
                }
                read(tool, &path);
            }
        }
    }

    pub(super) fn read(&self, cache: &Path, cancelled: &impl Fn() -> bool) -> Roots {
        let mut state = self.lock();
        let mut roots = self.read_homes(&mut state, cache, cancelled);
        roots.apart = (state.apart_since).is_some_and(|at| at.elapsed() < APART);
        let homes = state.homes.iter();
        let copied = homes.filter_map(|home| Some((home.path.clone(), home.current.clone()?)));
        *self.copied() = copied.collect();
        roots
    }

    /// Scans the homes on their own from now on, because one of them can be too slow.
    pub(super) fn separate(&self, roots: &mut Roots) {
        self.lock().apart_since = Some(Instant::now());
        roots.apart = true;
    }

    fn read_homes(&self, state: &mut State, cache: &Path, cancelled: &impl Fn() -> bool) -> Roots {
        // Recheck the running set before reusing any UNC path. A cached path
        // can outlive its distribution even within the discovery interval.
        let listed = Instant::now();
        let Ok(mounts) = self.running() else {
            // The copies stay for the next pass.
            state.no_answer = true;
            return Roots::default();
        };
        state.no_answer = false;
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
        if copy {
            state.pass += 1;
        }
        if !same {
            state.apart_since = None;
        }
        let mut previous = std::mem::take(&mut state.homes);
        let mut roots = Roots::default();
        let mut profiles = Vec::new();
        let mut read = Vec::new();
        for mount in &mounts {
            let running = || Ok(self.running()?.contains(mount));
            let guard = Guard::new(cancelled, &running, listed);
            let first = state.homes.len();
            let finished = (|| {
                guard.tick()?;
                let mut found = Roots::default();
                let mut sessions = Vec::new();
                for path in homes(&mount.path, &previous) {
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
                    let mut in_place: Vec<_> = in_place;
                    in_place.extend(senpi_project_children(&home.path));
                    if !in_place.is_empty() {
                        found.homes.push(reports::Logs {
                            home: home.path.clone(),
                            tools: in_place.iter().map(|(tool, _)| *tool).collect(),
                            pass: state.pass,
                            reports: home.logs.clone(),
                        });
                    }
                    found.in_place.extend(in_place);
                    found.titles.extend::<Vec<_>>(titles);
                    found.titles.extend(file_roots(&home.path, COPIED_ROOTS));
                    sessions.extend(minimax::profiles(&home.path, &|| guard.tick().is_err()));
                    if let Some(snapshot) = &home.current {
                        found.copies.push(reports::Copy {
                            snapshot: snapshot.clone(),
                            reports: home.reports.clone(),
                            checks: home.checks.clone(),
                        });
                    }
                }
                // The scanner opens these folders next.
                guard.check()?;
                Ok((found, sessions))
            })();
            let (found, sessions) = match finished {
                Ok(found) => found,
                // Nothing of a stopped distribution is used or opened again.
                Err(Halted::Stopped) => {
                    state.homes.truncate(first);
                    continue;
                }
                Err(halted) => {
                    state.no_answer = halted == Halted::NoAnswer;
                    state.homes.append(&mut previous);
                    return Roots::default();
                }
            };
            roots.in_place.extend(found.in_place);
            roots.titles.extend(found.titles);
            roots.copies.extend(found.copies);
            roots.homes.extend(found.homes);
            profiles.extend(sessions);
            read.push(mount.clone());
        }
        if !profiles.is_empty() {
            let running = || {
                let running = self.running()?;
                Ok(read.iter().all(|mount| running.contains(mount)))
            };
            let guard = Guard::new(cancelled, &running, listed);
            match guard.check() {
                Ok(()) => {
                    let old = state.roots.minimax.take();
                    let stop = || guard.tick().is_err();
                    roots.minimax = minimax::stage(cache, &profiles, old, &stop);
                }
                Err(Halted::NoAnswer) => {
                    state.no_answer = true;
                    return Roots::default();
                }
                Err(_) => (),
            }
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

    pub(super) fn invalidate(&self) {
        let mut state = self.lock();
        state.read_at = None;
        for home in &state.homes {
            home.reports.retry();
            home.checks.retry();
            home.logs.retry();
        }
    }

    /// The distributions, homes and folders of the last read, unless one is under way.
    fn current(&self) -> Option<(Vec<Mount>, Vec<PathBuf>, Roots)> {
        let state = self.state.try_lock().ok()?;
        let homes = state.homes.iter().map(|home| home.path.clone()).collect();
        state.read_at?;
        Some((state.mounts.clone(), homes, state.roots.clone()))
    }

    /// The names of the distributions that were running at the last read.
    pub(super) fn mounted(&self) -> BTreeSet<String> {
        let state = self.lock();
        let names = state.mounts.iter().map(|mount| mount.name.clone());
        names.collect()
    }

    /// Claude Code sessions that OpenCode ran, for homes that were counted.
    pub(super) fn claims(&self) -> Vec<Claim> {
        let state = self.lock();
        if state.no_answer {
            return Vec::new();
        }
        state
            .homes
            .iter()
            .filter(|home| !home.missing())
            .flat_map(|home| {
                let by_opencode = home.copies(Tool::OpenCode);
                home.claude_sessions().map(move |session| Claim {
                    session: session.clone(),
                    by_opencode,
                })
            })
            .collect()
    }

    /// What the totals are missing, if anything.
    pub(super) fn notice(&self) -> Option<String> {
        let state = self.lock();
        let homes = &state.homes;
        let list = |message: &str, names: BTreeSet<&str>| {
            let names: Vec<_> = names.into_iter().collect();
            (!names.is_empty()).then(|| format!("{message}: {}.", names.join(", ")))
        };
        let large = homes.iter().flat_map(|home| home.left_out.iter().copied());
        let unread = homes.iter().flat_map(|home| &home.unread);
        let messages = [
            state
                .no_answer
                .then(|| "WSL didn't answer, so totals may be low.".to_owned()),
            list(
                "Too large to copy from WSL, so not counted",
                large.collect(),
            ),
            list(
                "Could not copy every file from WSL, so totals may be low",
                unread.map(|tool| tool.name()).collect(),
            ),
            homes
                .iter()
                .any(Home::missing)
                .then(|| "Could not read some WSL usage, so totals may be low.".to_owned()),
        ];
        let messages: Vec<_> = messages.into_iter().flatten().collect();
        (!messages.is_empty()).then(|| messages.join(" "))
    }
}

/// Removes copies a crashed run left behind. Only the files and folders staging creates
/// are named or marked, so anything else stays in place.
pub(super) fn clean_leftovers(cache: &Path) {
    let staging = &cache.join(STAGING);
    if !safe_dir(staging) {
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
        } else if let Some((process, stage)) = name.split_once('-')
            && number(process)
            && number(stage)
            && process != own
        {
            snapshots::clean_numbered(&folder);
        } else {
            snapshots::clean(folder);
        }
    }
}

/// Lists the running distributions without starting any.
fn running_distros() -> Result<Vec<String>, NoAnswer> {
    list(&["--list", "--running", "--quiet"])
}

fn list(arguments: &[&str]) -> Result<Vec<String>, NoAnswer> {
    // Tests never ask this computer's WSL.
    if cfg!(test) || !installed() {
        return Ok(Vec::new());
    }
    let exe = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32/wsl.exe"))
        .filter(|exe| exe.is_absolute())
        .ok_or(NoAnswer)?;
    let mut command = Command::new(exe);
    command.args(arguments);
    list_distros(command)
}

fn list_distros(mut command: Command) -> Result<Vec<String>, NoAnswer> {
    let mut child = in_background(&mut command)
        .env("WSL_UTF8", "1")
        .env_remove(crate::hub::SECRET_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| NoAnswer)?;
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
        .and_then(|bytes| parse_distros(&bytes))
        .ok_or(NoAnswer)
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

fn parse_distros(bytes: &[u8]) -> Option<Vec<String>> {
    if !(bytes.starts_with(&[0xff, 0xfe]) || bytes.contains(&0)) {
        return std::str::from_utf8(bytes).ok().map(distinct_distros);
    }
    let (units, []) = bytes.as_chunks::<2>() else {
        return None;
    };
    let units: Vec<_> = units.iter().copied().map(u16::from_le_bytes).collect();
    String::from_utf16(&units)
        .ok()
        .map(|text| distinct_distros(&text))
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

pub(super) fn distribution_name(path: &Path) -> Option<&str> {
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

/// The running distributions, listed once when a WSL path first needs them. Opening a path in a
/// stopped distribution would start it.
#[derive(Default)]
pub(crate) struct RunningDistributions {
    names: OnceCell<Vec<String>>,
    /// A local folder that stands for one in a stopped distribution.
    #[cfg(test)]
    stopped: Option<PathBuf>,
}

impl RunningDistributions {
    pub(crate) fn reaches(&self, path: &Path) -> bool {
        #[cfg(test)]
        if self.stands_for_stopped(path) {
            self.names.get_or_init(Vec::new);
            return false;
        }
        distribution_name(path).is_none_or(|requested| {
            self.names
                .get_or_init(|| running_distros().unwrap_or_default())
                .iter()
                .any(|current| current.eq_ignore_ascii_case(requested))
        })
    }

    /// Whether `reaches` would list the distributions now.
    pub(super) fn must_list(&self, path: &Path) -> bool {
        #[cfg(test)]
        if self.stands_for_stopped(path) {
            return self.names.get().is_none();
        }
        self.names.get().is_none() && distribution_name(path).is_some()
    }

    /// Whether a folder is on this PC, so opening it can't wait for a network share.
    pub(super) fn holds(&self, folder: &Path) -> bool {
        if distribution_name(folder).is_some() {
            self.reaches(folder)
        } else {
            local_directory(folder) == Some(true)
        }
    }

    #[cfg(test)]
    pub(in crate::usage) fn fixture(names: &[&str]) -> Self {
        let names: Vec<_> = names.iter().map(|name| (*name).to_owned()).collect();
        Self {
            names: names.into(),
            stopped: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn without(folder: &Path) -> Self {
        Self {
            names: OnceCell::new(),
            stopped: Some(folder.canonicalize().unwrap()),
        }
    }

    #[cfg(test)]
    fn stands_for_stopped(&self, path: &Path) -> bool {
        self.stopped.as_ref().is_some_and(|stopped| {
            path.canonicalize()
                .is_ok_and(|path| path.starts_with(stopped))
        })
    }
}

pub(crate) fn path_is_available(path: &Path) -> bool {
    RunningDistributions::default().reaches(path)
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

/// The Linux homes of one distribution. If they can't be listed, the ones read before stay.
fn homes(mount: &Path, previous: &[Home]) -> Vec<PathBuf> {
    let root = mount.join("home");
    let listed = safe_dir(&root).then(|| root.read_dir());
    let mut homes: Vec<_> = match listed {
        Some(Ok(entries)) => child_directories(entries, usize::MAX)
            .take(MAX_HOMES)
            .collect(),
        Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => previous
            .iter()
            .filter(|home| home.path.parent() == Some(&root))
            .map(|home| home.path.clone())
            .collect(),
        _ => Vec::new(),
    };
    homes.extend(Some(mount.join("root")).filter(|path| safe_dir(path)));
    homes
}

/// Finds the folders below `home` that match `pattern`, where `*` is any folder name.
/// Redirected folders are rejected before anything in them is read, including a Linux
/// home which symlinks its configuration onto the Windows filesystem. `unread` gets the
/// folders that are there and can't be read now.
fn safe_folders(
    home: &Path,
    pattern: &str,
    entries: &mut usize,
    unread: &mut Vec<PathBuf>,
    tick: &dyn Fn() -> Result<(), Halted>,
) -> Result<Vec<PathBuf>, Halted> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.split('/') {
        let mut next = Vec::new();
        for folder in found {
            if part != "*" {
                next.push(folder.join(part));
                continue;
            }
            let listed = match fs::read_dir(home.join(&folder)) {
                Ok(listed) => listed,
                Err(error) => {
                    if error.kind() != io::ErrorKind::NotFound {
                        unread.push(folder);
                    }
                    continue;
                }
            };
            for entry in listed {
                tick()?;
                if *entries == 0 {
                    break;
                }
                *entries -= 1;
                match entry {
                    Ok(entry) => next.push(folder.join(entry.file_name())),
                    Err(_) => unread.push(folder.clone()),
                }
            }
        }
        found = Vec::new();
        for folder in next {
            tick()?;
            match fs::symlink_metadata(home.join(&folder)) {
                Ok(meta) if meta.is_dir() && ordinary(&meta) => found.push(folder),
                Err(error) if error.kind() != io::ErrorKind::NotFound => unread.push(folder),
                _ => (),
            }
        }
    }
    Ok(found)
}

fn safe_folder(home: &Path, path: &str) -> Option<PathBuf> {
    let folders = safe_folders(home, path, &mut 0, &mut Vec::new(), &|| Ok(())).ok()?;
    folders.first().map(|folder| home.join(folder))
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
    let host = root.join("agent-host");
    let hosted = ordinary_if_present(&host, Metadata::is_dir)?
        && ordinary_if_present(&host.join("sessions"), Metadata::is_dir)?;

    // Tokscale derives the unified log and the agent host's sessions as siblings of the
    // sessions directory, even when the legacy directory was never created.
    (legacy || unified || hosted).then_some(sessions)
}

fn ordinary_if_present(path: &Path, kind: impl FnOnce(&Metadata) -> bool) -> Option<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if kind(&metadata) && ordinary(&metadata) => Some(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Some(false),
        _ => None,
    }
}
