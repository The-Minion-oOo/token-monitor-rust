use std::fs::{self, DirEntry, Metadata};
use std::io::{self, ErrorKind, Read};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows_sys::w;

use super::{CREATE_NO_WINDOW, Tool};
use crate::transcripts::ordinary;

use snapshots::Snapshots;
mod minimax;
mod snapshots;

const DISCOVERY_TTL: Duration = Duration::from_secs(30);
const STAGING: &str = "wsl-staging";
const LIST_TIMEOUT: Duration = Duration::from_secs(5);
const LIST_LIMIT: u64 = 16_384;
const MAX_DISTROS: usize = 24;
const MAX_HOMES: usize = 32;
const MAX_SENPI_PROJECTS: usize = 128;

const FILE_ROOTS: &[(Tool, &str)] = &[
    (Tool::Codex, ".codex/sessions"),
    (Tool::Codex, ".codex/archived_sessions"),
    (Tool::Claude, ".claude/projects"),
    (Tool::Claude, ".claude/transcripts"),
    (Tool::OpenCode, ".local/share/opencode/storage/message"),
    (Tool::OpenClaw, ".openclaw/agents"),
    (Tool::OpenClaw, ".clawdbot/agents"),
    (Tool::OpenClaw, ".moltbot/agents"),
    (Tool::OpenClaw, ".moldbot/agents"),
    (Tool::Kimi, ".kimi/sessions"),
    (Tool::Kimi, ".kimi-code/sessions"),
    (Tool::Qwen, ".qwen/projects"),
    (Tool::Grok, ".grok"),
    (Tool::Gemini, ".gemini/tmp"),
    (Tool::Copilot, ".copilot/otel"),
    (Tool::Amp, ".local/share/amp/threads"),
    (
        Tool::Kilo,
        ".config/Code/User/globalStorage/kilocode.kilo-code/tasks",
    ),
    (
        Tool::Kilo,
        ".vscode-server/data/User/globalStorage/kilocode.kilo-code/tasks",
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
    (Tool::Zcode, ".zcode/projects"),
    (Tool::Kiro, ".kiro/sessions"),
    (Tool::CodeBuddy, ".codebuddy/projects"),
    (Tool::WorkBuddy, ".workbuddy/projects"),
    (Tool::WorkBuddy, ".workbuddy-ai/projects"),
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

#[derive(Default)]
pub(crate) struct Sources {
    cache: Mutex<Option<Discovery>>,
    cleaned: OnceLock<()>,
}

struct Discovery {
    read_at: Instant,
    distributions: Vec<String>,
    roots: Roots,
}

#[derive(Clone, Default)]
pub(super) struct Roots {
    pub roots: Vec<(Tool, PathBuf)>,
    pub snapshots: Arc<Snapshots>,
    pub minimax: Option<Arc<minimax::Projection>>,
}

impl Sources {
    pub(super) fn read(&self, cache_path: &Path, cancelled: &impl Fn() -> bool) -> Roots {
        let mut cache = self.cache.lock().unwrap_or_else(|error| error.into_inner());
        self.cleaned
            .get_or_init(|| clean_leftovers(&cache_path.join(STAGING)));
        // Recheck the running set before reusing any UNC path. A cached path
        // can outlive its distribution even within the discovery interval.
        let distributions = running_distros();
        if cancelled() {
            return Roots::default();
        }
        if let Some(cached) = &*cache
            && cached.distributions == distributions
            && cached.read_at.elapsed() < DISCOVERY_TTL
        {
            let mut roots = cached.roots.clone();
            roots
                .roots
                .retain(|(tool, path)| cached_root_available(*tool, path));
            return roots;
        }
        let mut roots = Roots::default();
        let mut published = Vec::new();
        let mut profiles = Vec::new();
        for distribution in &distributions {
            if cancelled() {
                return Roots::default();
            }
            let mount = PathBuf::from(format!(r"\\wsl$\{distribution}"));
            for home in homes(mount) {
                if cancelled() {
                    return Roots::default();
                }
                roots.roots.extend(file_roots(&home));
                profiles.extend(minimax::profiles(&home, cancelled));
                if let Some(path) = snapshots::published(&home) {
                    published.push(path);
                }
            }
        }
        let previous = cache.as_ref().map(|cached| &cached.roots);
        roots.snapshots = previous
            .map(|roots| roots.snapshots.clone())
            .filter(|snapshots| snapshots.current(&published))
            .unwrap_or_else(|| Arc::new(Snapshots::stage(cache_path, &published, cancelled)));
        roots.minimax = minimax::stage(
            cache_path,
            &profiles,
            previous.and_then(|roots| roots.minimax.clone()),
            cancelled,
        );
        if cancelled() {
            return Roots::default();
        }
        *cache = Some(Discovery {
            read_at: Instant::now(),
            distributions,
            roots: roots.clone(),
        });
        roots
    }

    pub(super) fn invalidate(&self) {
        *self.cache.lock().unwrap_or_else(|error| error.into_inner()) = None;
    }
}

/// Removes copies a crashed run left behind. Each profile has one running app, and only
/// the files and folders staging creates are named, so anything else stays in place.
fn clean_leftovers(staging: &Path) {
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
        } else if let Some((process, stage)) = name.split_once('-')
            && number(process)
            && number(stage)
            && process != own
        {
            snapshots::clean(&folder);
        }
    }
}

fn running_distros() -> Vec<String> {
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
        .args(["--list", "--running", "--quiet"])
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

fn file_roots(home: &Path) -> Vec<(Tool, PathBuf)> {
    FILE_ROOTS
        .iter()
        .filter_map(|&(tool, path)| {
            let mut candidate = home.to_owned();
            // Reject redirected roots before traversing into them, including a Linux
            // home which symlinks its configuration onto the Windows filesystem.
            for part in path.split('/') {
                candidate.push(part);
                if !safe_dir(&candidate) {
                    return None;
                }
            }
            if tool == Tool::Grok {
                return grok_sessions(&candidate).map(|sessions| (tool, sessions));
            }
            Some((tool, candidate))
        })
        .chain(senpi_project_children(home))
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_inventory_handles_both_output_encodings_and_rejects_unusable_mounts() {
        let sample = "\u{feff}Ubuntu 24.04\r\nDebian\r\ndebian\r\ndocker-desktop\r\n..\\something\r\nname,extra\r\n";
        let expected = ["Debian", "Ubuntu 24.04"];
        assert_eq!(parse_distros(sample.as_bytes()), expected);
        let wide: Vec<_> = sample.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(parse_distros(&wide), expected);
        assert!(parse_distros(&[0xff, 0xfe, 0]).is_empty());
        assert!(parse_distros(b"").is_empty());
    }

    #[test]
    fn leftover_staging_is_removed_without_touching_other_files() {
        let cache = tempfile::tempdir().unwrap();
        let staging = cache.path().join(STAGING);
        let session = "v2/sessions/0000/00/00/00000";
        let own = std::process::id();
        let write = |path: String| {
            let path = staging.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"fixture").unwrap();
            path
        };
        for path in [
            "0-0/0/state.db".to_owned(),
            "0-0/1/state.db-wal".to_owned(),
            format!("minimax-aB3dE6/{session}/messages.jsonl"),
            format!("minimax-0-aB3dE6/{session}/manifest.json"),
        ] {
            write(path);
        }
        fs::create_dir(staging.join("0-1")).unwrap();
        let kept = [
            "0-2/0/notes.txt".to_owned(),
            "0-2/state.db".to_owned(),
            "0-2/keep/state.db".to_owned(),
            "backup/0/state.db".to_owned(),
            "state.db".to_owned(),
            format!("{own}-0/0/state.db"),
            format!("minimax-{own}-aB3dE6/{session}/manifest.json"),
            format!("minimax-0-fF3dE6/{session}/notes.txt"),
            format!("minimax-notes/{session}/manifest.json"),
        ]
        .map(write);
        clean_leftovers(&staging);
        assert!(kept.iter().all(|path| path.is_file()));
        for gone in ["0-0", "0-1", "minimax-aB3dE6", "minimax-0-aB3dE6"] {
            assert!(!staging.join(gone).exists(), "{gone}");
        }
    }

    #[test]
    fn registers_unified_grok_without_a_legacy_directory() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path();
        let logs = home.join(".grok/logs");
        let unified = logs.join("unified.jsonl");
        let sessions = home.join(".grok/sessions");
        fs::create_dir_all(&logs).unwrap();
        assert!(file_roots(home).is_empty());

        fs::write(&unified, b"{}\n").unwrap();
        let roots = file_roots(home);
        assert_eq!(roots, [(Tool::Grok, sessions.clone())]);
        assert!(cached_root_available(roots[0].0, &roots[0].1));

        fs::create_dir(&sessions).unwrap();
        assert_eq!(file_roots(home), [(Tool::Grok, sessions.clone())]);
        fs::remove_file(&unified).unwrap();
        assert_eq!(file_roots(home), [(Tool::Grok, sessions)]);

        // A usable legacy directory must not authorize an unexpected sibling.
        fs::create_dir(&unified).unwrap();
        assert!(file_roots(home).is_empty());
        assert!(!cached_root_available(roots[0].0, &roots[0].1));
    }

    #[test]
    fn applies_the_child_entry_limit_before_filtering() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(root.join("00-unrelated"), b"").unwrap();
        let project = root.join("10-project");
        fs::create_dir(&project).unwrap();
        let mut entries = fs::read_dir(root)
            .unwrap()
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        entries.sort_by_key(DirEntry::file_name);
        let mut entries = entries.into_iter().map(Ok);
        assert!(child_directories(entries.by_ref(), 1).next().is_none());
        assert_eq!(child_directories(entries, 1).collect::<Vec<_>>(), [project]);
    }

    #[test]
    fn identifies_wsl_paths_without_accessing_the_mount() {
        for path in [
            r"\\wsl$\Ubuntu\root\.codex\sessions",
            r"\\?\UNC\WSL.LOCALHOST\Ubuntu\root\.codex\sessions",
        ] {
            assert_eq!(distribution_name(Path::new(path)), Some("Ubuntu"));
        }
        assert_eq!(
            distribution_name(Path::new(r"\\server\home\session.jsonl")),
            None
        );
    }
}
