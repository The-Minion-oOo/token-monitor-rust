use super::wsl::{RunningDistributions, path_is_available};
use super::{Config, Tool};
#[cfg(windows)]
use crate::platform::known_folder;
use crate::platform::{
    LOCAL_FOLDER, LOCAL_VARIABLE, ROAMING_FOLDER, ROAMING_VARIABLE, absolute, local_app_data,
    roaming_app_data, user_home,
};
use crate::scanner_report::{CLAUDE_DESKTOP_SESSIONS, cc_mirror_projects, claude_desktop_roots};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData};

/// Every VS Code extension logs here. CodeBuddy is one of them.
const CODE_LOGS: &str = "Code/logs";

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn nonblank_path(key: &str) -> Option<PathBuf> {
    env::var(key)
        .ok()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
}

fn xdg_data(home: &Path) -> PathBuf {
    nonblank_path("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
}

pub(super) fn amp_legacy(home: &Path) -> PathBuf {
    xdg_data(home).join("amp/threads")
}

fn opencode_override() -> Option<PathBuf> {
    env::var("OPENCODE_DB")
        .ok()
        .map(|p| PathBuf::from(p.trim()))
        .filter(|path| !path.as_os_str().is_empty())
}

pub(super) fn opencode_databases(home: &Path, running: &RunningDistributions) -> Vec<PathBuf> {
    let mut found = match opencode_override() {
        Some(path) if !running.reaches(&path) => Vec::new(),
        Some(path) if path.is_file() => vec![path],
        _ => opencode_databases_in(&xdg_data(home).join("opencode"), running),
    };
    for orca in orca_folders(home) {
        let accounts = orca.join(ORCA_OPENCODE);
        if !running.reaches(&accounts) {
            continue;
        }
        let mut accounts: Vec<_> = accounts
            .read_dir()
            .into_iter()
            .flatten()
            .flatten()
            .map(|account| account.path().join("data/opencode"))
            .collect();
        accounts.sort();
        found.extend(
            accounts
                .iter()
                .flat_map(|account| opencode_databases_in(account, running)),
        );
    }
    found
}

/// Orca keeps the OpenCode accounts it manages here, each with its own data folder.
const ORCA_OPENCODE: &str = "managed-data-accounts/opencode";

/// Where Orca and T3 Code start Antigravity, with a folder for each agent.
const ANTIGRAVITY_HOSTS: [&str; 3] = [
    "agy-sessions",
    "antigravity-chat",
    "userdata/providers/antigravity",
];

fn orca_folders(home: &Path) -> Vec<PathBuf> {
    let bases = ["AppData/Roaming", "Library/Application Support", ".config"];
    let mut folders: Vec<_> = bases.map(|base| home.join(base).join("orca")).into();
    let app_data = env_path(ROAMING_VARIABLE).map(|base| base.join("orca"));
    let own = [app_data, env_path("ORCA_USER_DATA_PATH")];
    for folder in own.into_iter().flatten().filter(|path| path.is_absolute()) {
        if !folders.iter().any(|known| same_folder(known, &folder)) {
            folders.push(folder);
        }
    }
    folders
}

fn t3_folder(home: &Path) -> PathBuf {
    let set = env::var("T3CODE_HOME").unwrap_or_default();
    let set = set.trim();
    match set.strip_prefix("~/").or_else(|| set.strip_prefix("~\\")) {
        _ if set.is_empty() => home.join(".t3"),
        _ if set == "~" => home.to_owned(),
        Some(below) => home.join(below),
        None => set.into(),
    }
}

/// Where Antigravity keeps its conversations, its own folders before those of Orca and T3 Code.
pub(super) fn antigravity_conversations(
    home: &Path,
    running: &RunningDistributions,
) -> Vec<PathBuf> {
    let mut folders: Vec<_> = ide_roots(home, &xdg_data(home))
        .into_iter()
        .filter(|(tool, path)| *tool == Tool::Antigravity && path.ends_with("conversations"))
        .map(|(_, path)| path)
        .collect();
    let [sessions, chats, t3] = ANTIGRAVITY_HOSTS;
    let hosts = orca_folders(home)
        .into_iter()
        .flat_map(|orca| [sessions, chats].map(|name| (orca.join(name), "conversations")))
        .chain([(t3_folder(home).join(t3), "antigravity-acp/conversations")]);
    for (host, below) in hosts.filter(|(host, _)| running.reaches(host)) {
        let agents = host.read_dir().into_iter().flatten().flatten();
        let mut agents: Vec<_> = agents.map(|agent| agent.path().join(below)).collect();
        agents.sort_unstable();
        folders.extend(agents);
    }
    folders.retain(|folder| running.reaches(folder));
    folders
}

fn opencode_databases_in(folder: &Path, running: &RunningDistributions) -> Vec<PathBuf> {
    let Some(entries) = running
        .reaches(folder)
        .then(|| folder.read_dir().ok())
        .flatten()
    else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let channel = name
                .strip_prefix("opencode-")
                .and_then(|name| name.strip_suffix(".db"));
            (name == "opencode.db"
                || channel.is_some_and(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                }))
            .then(|| entry.path())
        })
        .collect();
    paths.sort();
    paths
}

fn owned(
    tool: Tool,
    paths: impl IntoIterator<Item = PathBuf>,
) -> impl Iterator<Item = (Tool, PathBuf)> {
    paths.into_iter().map(move |path| (tool, path))
}

fn tracked(
    config: &Config,
    roots: impl IntoIterator<Item = (Tool, PathBuf)>,
) -> impl Iterator<Item = PathBuf> {
    roots
        .into_iter()
        .filter(|(tool, _)| config.tracks(*tool))
        .filter_map(|(_, path)| absolute(path).ok())
}

/// The folders of the tracked tools that stay the same while the collector runs.
pub(super) fn watch_roots(config: &Config) -> Vec<PathBuf> {
    tracked(config, fixed_watch_roots(config)).collect()
}

/// The same folders and the ones that can change, each with its tool.
pub(super) fn tool_watch_roots(config: &Config) -> Vec<(Tool, PathBuf)> {
    fixed_watch_roots(config)
        .chain(extra_cli_tool_roots(&config.scanner_home))
        .chain(owned(Tool::Kimi, kimi_work_root()))
        .filter(|(tool, _)| config.tracks(*tool))
        .filter_map(|(tool, path)| Some((tool, absolute(path).ok()?)))
        .collect()
}

fn fixed_watch_roots(config: &Config) -> impl Iterator<Item = (Tool, PathBuf)> + use<> {
    let antigravity = config
        .antigravity_cache_ready
        .then(|| config.antigravity_cache.clone());
    let cursor = config.cursor_error.is_none().then(|| {
        let private =
            (!config.uses_private_cursor_cache()).then(|| config.cache.join("cursor-cache"));
        private.into_iter().chain([config.cursor_cache.clone()])
    });
    let caches = owned(Tool::Amp, [config.amp_exports.clone()])
        .chain(owned(Tool::Antigravity, antigravity))
        .chain(owned(Tool::Cursor, cursor.into_iter().flatten()));
    config
        .roots()
        .chain(tool_roots(&config.scanner_home))
        .chain(caches)
}

pub(super) fn windows_wal_roots(config: &Config) -> Vec<super::watch_fallback::Root> {
    use super::watch_fallback::{Root, append_wal, database_wal, is_wal};

    let override_wal = config
        .tracks(Tool::OpenCode)
        .then(opencode_override)
        .flatten()
        .and_then(|path| absolute(path).ok())
        .map(|path| append_wal(&path));
    let mut roots: Vec<_> = fixed_watch_roots(config)
        .chain(extra_cli_tool_roots(&config.scanner_home))
        .filter(|(tool, _)| config.tracks(*tool))
        .filter_map(|(tool, path)| {
            let path = absolute(path).ok()?;
            if is_wal(&path) || database_wal(&path).is_some() {
                return Some(Root::direct(path));
            }
            match tool {
                Tool::OpenCode if path.ends_with("opencode") || path.ends_with(ORCA_OPENCODE) => {}
                Tool::Hermes | Tool::Goose => {}
                Tool::Antigravity
                    if path.ends_with("conversations")
                        || ANTIGRAVITY_HOSTS.iter().any(|name| path.ends_with(name)) => {}
                Tool::CatPaw => return Some(Root::direct(path)),
                _ => return None,
            }
            Some(Root::tree(path))
        })
        .chain(override_wal.map(Root::direct))
        .collect();
    if config.tracks(Tool::Codex) {
        roots.extend(
            [config.codex_home.clone(), config.codex_home.join("sqlite")]
                .into_iter()
                .filter_map(|path| absolute(path).ok())
                .map(Root::titles),
        );
    }
    roots
}

/// The folders of the tracked tools that can change while the collector runs.
pub(super) fn changing_watch_roots(config: &Config) -> Vec<PathBuf> {
    let kimi = owned(Tool::Kimi, kimi_work_root());
    let roots = extra_cli_tool_roots(&config.scanner_home);
    let mut roots: Vec<_> = tracked(config, roots.into_iter().chain(kimi)).collect();
    roots.sort_unstable();
    roots.dedup();
    roots
}

fn tool_roots(home: &Path) -> Vec<(Tool, PathBuf)> {
    let xdg = xdg_data(home);
    let mut roots = vec![(Tool::OpenCode, xdg.join("opencode"))];
    for orca in orca_folders(home) {
        roots.push((Tool::OpenCode, orca.join(ORCA_OPENCODE)));
        let agents = ANTIGRAVITY_HOSTS[..2].iter().map(|name| orca.join(name));
        roots.extend(owned(Tool::Antigravity, agents));
    }
    let t3 = t3_folder(home).join(ANTIGRAVITY_HOSTS[2]);
    roots.push((Tool::Antigravity, t3));
    if let Some(path) = opencode_override().and_then(|p| absolute(p).ok())
        && let Some(parent) = path.parent()
    {
        roots.push((Tool::OpenCode, parent.to_path_buf()));
    }

    if let Some(path) = env::var("HERMES_HOME")
        .ok()
        .filter(|p| !p.trim().is_empty())
    {
        roots.push((Tool::Hermes, PathBuf::from(path)));
    } else {
        let local = env_path("LOCALAPPDATA").map(|p| p.join("hermes"));
        let homes = [home.join(".hermes"), home.join("AppData/Local/hermes")];
        roots.extend(owned(Tool::Hermes, homes.into_iter().chain(local)));
    }

    let mut goose = Vec::new();
    if let Some(path) = env_path("GOOSE_PATH_ROOT").filter(|p| p.is_absolute()) {
        goose.push(path.join("data/sessions"));
    } else {
        let desktop = "Block/goose/data/sessions";
        if let Some(path) = env_path("APPDATA") {
            goose.push(path.join(desktop));
        } else {
            goose.push(home.join("AppData/Roaming").join(desktop));
            let native = cfg!(windows).then(roaming_app_data).flatten();
            goose.extend(native.map(|p| p.join(desktop)));
        }
        goose.extend([
            xdg.join("goose/sessions"),
            home.join("Library/Application Support/goose/sessions"),
            home.join("Library/Application Support/Block/goose/sessions"),
            home.join(".local/share/Block/goose/sessions"),
        ]);
    }
    roots.extend(owned(Tool::Goose, goose));
    roots.extend(ide_roots(home, &xdg));
    roots.extend(cli_roots(home, &xdg));
    roots.extend(desktop_roots(home, &xdg));
    roots.extend(regional_roots(home));
    roots.extend(cli_archive_roots(home, &xdg));
    roots.extend(owned(Tool::Claude, claude_desktop_roots(home)));
    roots
}

/// The tools with a source folder or file on this device. It only looks at names, but a
/// network folder can be slow, so call it from a worker.
pub(crate) fn tool_sources(config: &Config) -> BTreeMap<Tool, Vec<ToolSource>> {
    find_sources(config, &RunningDistributions::default(), holds_sessions)
}

/// The source folders and files that can be read now. It can be slow like `tool_sources`.
pub(super) fn reachable(config: &Config) -> BTreeMap<Tool, BTreeSet<String>> {
    let readable = |path: &Path| {
        path.metadata()
            .is_ok_and(|found| !found.is_dir() || path.read_dir().is_ok())
    };
    find_sources(config, &RunningDistributions::default(), readable)
        .into_iter()
        .map(|(tool, sources)| {
            let found = sources.into_iter().filter(|source| source.exists);
            // Tests keep nothing about this computer.
            #[cfg(test)]
            let found = found.filter(|source| source.path.starts_with(&config.home));
            let paths = found.map(|source| source.path.to_string_lossy().into_owned());
            (tool, paths.collect())
        })
        .collect()
}

/// A folder or file that a tool's usage is read from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolSource {
    pub path: PathBuf,
    pub exists: bool,
}

fn find_sources(
    config: &Config,
    running: &RunningDistributions,
    holds_sessions: impl Fn(&Path) -> bool,
) -> BTreeMap<Tool, Vec<ToolSource>> {
    let filled = |path: &Path| path.read_dir().is_ok_and(|mut dir| dir.next().is_some());
    let caches = [
        (Tool::Amp, config.amp_exports.clone()),
        (Tool::Antigravity, config.antigravity_cache.clone()),
    ];
    let cursor = config.cursor_cache.clone();
    let rows = known_roots(config, running)
        .map(|(tool, path)| (tool, running.reaches(&path) && holds_sessions(&path), path))
        .chain(
            caches
                .into_iter()
                .map(|(tool, path)| (tool, running.reaches(&path) && filled(&path), path)),
        )
        .chain([(
            Tool::Cursor,
            running.reaches(&cursor) && has_cursor_exports(cursor.clone()).unwrap_or(false),
            cursor,
        )]);
    let mut sources = BTreeMap::<Tool, Vec<ToolSource>>::new();
    for (tool, exists, path) in rows {
        let sources = sources.entry(tool).or_default();
        if !sources.iter().any(|source| source.path == path) {
            sources.push(ToolSource { path, exists });
        }
    }
    sources
}

fn known_roots<'a>(
    config: &'a Config,
    running: &RunningDistributions,
) -> impl Iterator<Item = (Tool, PathBuf)> + 'a {
    let home = &config.scanner_home;
    let config_folder = home.join(".config");
    let kiro = [
        scanner_app_data(home).join("Kiro"),
        config_folder.join("Kiro"),
        config_folder.join("kiro"),
    ]
    .map(|app| app.join("User/globalStorage/kiro.kiroagent"));
    config
        .roots_for(running)
        .chain(tool_roots(home))
        .chain(extra_cli_tool_roots(home))
        .chain(owned(Tool::Kimi, kimi_work_root()))
        .chain(owned(Tool::Kiro, kiro))
        .chain(super::agent_sources::fixed_roots(config))
}

/// Where some tools keep what they know about their sessions besides the usage, such as titles:
/// a database, a file, or a folder with a folder for each session.
pub(crate) fn session_stores(config: &Config) -> Vec<(Tool, PathBuf)> {
    let home = &config.scanner_home;
    let xdg = xdg_data(home);
    // A test must not open the databases of this computer, which the environment leads to.
    let own = |find: fn() -> Option<PathBuf>| (!cfg!(test)).then(find).flatten();
    let known =
        |path: &Path| !cfg!(test) || home.parent().is_some_and(|root| path.starts_with(root));
    let factory = home.join(".factory");
    let droid = ["cache/session-discovery-index.json", "sessions-index.json"];
    let cursor = scanner_app_data(home).join("Cursor/User/globalStorage/state.vscdb");
    let extra = config.extra_roots.iter().flat_map(|(&tool, paths)| {
        paths.iter().map(move |path| {
            let below = path.join("sessions");
            (tool, if below.is_dir() { below } else { path.clone() })
        })
    });
    let folders = cli_roots(home, &xdg)
        .into_iter()
        .chain(owned(Tool::Kimi, own(kimi_work_root)))
        .filter(|(_, path)| path.ends_with("sessions") && !path.ends_with("agent-host/sessions"))
        .chain(extra)
        .filter(|(tool, _)| matches!(tool, Tool::Grok | Tool::Kimi));
    let databases = cli_archive_roots(home, &xdg)
        .into_iter()
        .chain(regional_roots(home))
        .filter(|(tool, path)| {
            *tool == Tool::CatPaw
                || ["sessions.db", "db.sqlite", "workbuddy.db"]
                    .iter()
                    .any(|name| path.ends_with(name))
        });
    folders
        .chain(databases)
        .chain(owned(Tool::Droid, droid.map(|name| factory.join(name))))
        .chain([(Tool::Cursor, cursor)])
        .filter(|(_, path)| known(path))
        .collect()
}

/// The databases of T3 Code, the one of its newer versions first in each folder.
pub(crate) fn t3_databases(home: &Path) -> impl Iterator<Item = PathBuf> {
    let t3 = t3_folder(home);
    ["userdata", "dev/userdata", "dev"]
        .into_iter()
        .flat_map(move |folder| {
            ["statev2.sqlite", "state.sqlite"].map(|name| t3.join(folder).join(name))
        })
}

/// VS Code makes some of these folders for everyone, so they need a closer look.
fn holds_sessions(path: &Path) -> bool {
    if path.ends_with("workspaceStorage") {
        let mut workspaces = path.read_dir().into_iter().flatten().flatten();
        return workspaces.any(|workspace| workspace.path().join("chatSessions").is_dir());
    }
    !path.ends_with(CODE_LOGS) && path.exists()
}

pub(crate) fn dsh_sessions(home: &Path) -> PathBuf {
    nonblank_path("DSH_HOME")
        .unwrap_or_else(|| home.join(".dsh"))
        .join("sessions")
}

pub(crate) fn reasonix_state(home: &Path) -> PathBuf {
    configured_reasonix_state(home).unwrap_or_else(|| {
        if !cfg!(windows) {
            return home.join(".reasonix");
        }
        nonblank_path("APPDATA")
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("reasonix")
    })
}

fn configured_reasonix_state(home: &Path) -> Option<PathBuf> {
    ["REASONIX_STATE_HOME", "REASONIX_HOME"]
        .into_iter()
        .filter_map(|name| env::var(name).ok())
        .find_map(|value| {
            let expanded = expand_reasonix_path(&value);
            let path = expanded.trim();
            match path {
                "" => None,
                "~" => Some(home.to_owned()),
                path => path
                    .strip_prefix("~/")
                    .or_else(|| path.strip_prefix("~\\"))
                    .map(|relative| home.join(relative))
                    .or_else(|| absolute(path).ok()),
            }
        })
}

fn expand_reasonix_path(mut remaining: &str) -> String {
    let mut expanded = String::new();
    while let Some((prefix, expression)) = remaining.split_once("${") {
        let Some((expression, rest)) = expression.split_once('}') else {
            break;
        };
        expanded.push_str(prefix);
        let (name, default) = expression.split_once(":-").unwrap_or((expression, ""));
        let valid = !name.is_empty()
            && name.bytes().enumerate().all(|(index, byte)| {
                byte.is_ascii_alphabetic() || byte == b'_' || (index > 0 && byte.is_ascii_digit())
            });
        if valid {
            let value = env::var(name).ok().filter(|value| !value.is_empty());
            expanded.push_str(value.as_deref().unwrap_or(default));
        } else {
            expanded.push_str("${");
            expanded.push_str(expression);
            expanded.push('}');
        }
        remaining = rest;
    }
    expanded.push_str(remaining);
    expanded
}

fn cli_archive_roots(home: &Path, xdg: &Path) -> Vec<(Tool, PathBuf)> {
    let reasonix = reasonix_state(home);
    let appdata = home.join("AppData/Roaming");
    let mut roots = vec![
        (Tool::CommandCode, home.join(".commandcode/projects")),
        (Tool::Fx, home.join(".fx/sessions")),
        (Tool::Dsh, dsh_sessions(home)),
        (Tool::Reasonix, reasonix.join("stats")),
        (Tool::Reasonix, reasonix.join("sessions")),
        (Tool::Reasonix, reasonix.join("projects")),
    ];
    if cfg!(windows) && configured_reasonix_state(home).is_none() {
        let stats = roaming_app_data().map(|roaming| roaming.join("reasonix/stats"));
        roots.extend(owned(Tool::Reasonix, stats));
    }
    for base in [xdg.to_path_buf(), appdata.clone()]
        .into_iter()
        .chain(env_path("APPDATA"))
    {
        let devin = base.join("devin/cli");
        let paths = ["sessions", "sessions.db", "sessions.db-wal"].map(|name| devin.join(name));
        roots.extend(owned(Tool::Devin, paths));
    }
    for base in [
        appdata,
        home.join(".config"),
        home.join("Library/Application Support"),
    ]
    .into_iter()
    .chain(env_path("APPDATA"))
    .chain(env_path("XDG_CONFIG_HOME"))
    {
        for app in ["Devin", "devin"] {
            let user = base.join(app).join("User");
            let paths = ["acp-events", "acp-messages"].map(|name| user.join(name));
            roots.extend(owned(Tool::Devin, paths));
        }
    }
    roots
}

pub(super) fn minimax_profile(name: &str) -> bool {
    [".minimax", ".mavis"].into_iter().any(|base| {
        name == base
            || name
                .strip_prefix(base)
                .and_then(|part| part.strip_prefix('-'))
                .is_some_and(|part| !part.is_empty())
    })
}

fn extra_cli_tool_roots(home: &Path) -> Vec<(Tool, PathBuf)> {
    let vibe = nonblank_path("VIBE_HOME").unwrap_or_else(|| home.join(".vibe"));
    let jcode = nonblank_path("JCODE_HOME").unwrap_or_else(|| home.join(".jcode"));
    let reviews = home.join(".opencodereview/sessions");
    let raven = nonblank_path("RAVEN_HOME").unwrap_or_else(|| home.join(".raven"));
    let mut roots = vec![
        (Tool::Mistral, vibe.join("logs/session")),
        (Tool::Jcode, jcode.join("sessions")),
        (Tool::Junie, home.join(".junie/sessions")),
        (Tool::OpenCodeReview, reviews),
        (Tool::Raven, raven.join("telemetry")),
        (Tool::Augment, home.join(".augment/sessions")),
    ];
    let headless = env_path("TOKSCALE_HEADLESS_DIR").map_or_else(
        || {
            vec![
                home.join(".config/tokscale/headless"),
                home.join("Library/Application Support/tokscale/headless"),
            ]
        },
        |root| vec![root],
    );
    let runs = headless.iter().map(|root| root.join("codex"));
    roots.extend(owned(Tool::Codex, runs));
    let mut mcode: Vec<_> = headless.iter().map(|root| root.join("mcode")).collect();

    if let Some(path) = ["MINIMAX_DATA_DIR", "MAVIS_DATA_DIR"]
        .into_iter()
        .find_map(|name| {
            env::var(name)
                .ok()
                .map(|path| path.trim().to_owned())
                .filter(|path| !path.is_empty())
        })
    {
        mcode.push(PathBuf::from(path).join("v2/sessions"));
    } else {
        // These two anchors also let the watcher notice a new named profile.
        mcode.extend([home.join(".minimax"), home.join(".mavis")]);
        mcode.extend(
            std::fs::read_dir(home)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| {
                    entry.file_name().to_str().is_some_and(minimax_profile) && entry.path().is_dir()
                })
                .map(|entry| entry.path()),
        );
    }
    roots.extend(owned(Tool::Mcode, mcode));
    roots.extend(owned(Tool::PrimeAgent, prime_roots(home)));
    let mirrors = cc_mirror_projects(home).map(|(_, projects)| projects);
    roots.extend(owned(Tool::Claude, mirrors));
    roots
}

fn prime_roots(home: &Path) -> Vec<PathBuf> {
    let env_sessions = env::var("PRIME_AGENT_SESSION_DIR")
        .ok()
        .or_else(|| env::var("PRIME_AGENT_CODING_AGENT_SESSION_DIR").ok())
        .filter(|path| !path.is_empty());
    if let Some(path) = env_sessions {
        return prime_session_and_artifacts(prime_path(&path, home)).into();
    }
    let agent = env::var("PRIME_AGENT_CODING_AGENT_DIR")
        .ok()
        .filter(|path| !path.is_empty())
        .map(|path| prime_path(&path, home))
        .unwrap_or_else(|| home.join(".prime/agent"));
    let cwd = env::current_dir().ok();
    let global = agent.join("settings.json");
    let project = cwd
        .as_ref()
        .map(|cwd| cwd.join(".prime/agent/settings.json"));
    let setting = project
        .as_deref()
        .and_then(prime_session_setting)
        .or_else(|| prime_session_setting(&global));
    let session_roots = match setting.flatten() {
        Some(path) if path.is_empty() => cwd
            .map(|cwd| [cwd.clone(), cwd.join("session-artifacts")])
            .unwrap_or_else(|| [agent.join("sessions"), agent.join("session-artifacts")]),
        Some(path) => prime_session_and_artifacts(prime_path(&path, home)),
        None => [agent.join("sessions"), agent.join("session-artifacts")],
    };
    session_roots
        .into_iter()
        .chain([global])
        .chain(project)
        .collect()
}

fn prime_session_setting(path: &Path) -> Option<Option<String>> {
    if !path_is_available(path) {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(128 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 128 * 1024 {
        return None;
    }
    match serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()?
        .get("sessionDir")?
    {
        serde_json::Value::Null => Some(None),
        serde_json::Value::String(path) => Some(Some(path.clone())),
        _ => None,
    }
}

fn prime_path(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_owned()
    } else if let Some(path) = path.strip_prefix("~/") {
        home.join(path)
    } else {
        PathBuf::from(path)
    }
}

fn prime_session_and_artifacts(sessions: PathBuf) -> [PathBuf; 2] {
    let artifacts = sessions
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join("session-artifacts");
    [sessions, artifacts]
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let same = |a: &Path, b: &Path| a.as_os_str().eq_ignore_ascii_case(b.as_os_str());
    same(a, b)
        || path_is_available(a)
            && path_is_available(b)
            && matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if same(&a, &b))
}

/// The variables that say where a tool keeps its data.
const DATA_VARIABLES: [&str; 43] = [
    "APPDATA",
    "BB_DATA_DIR",
    "CLAUDE_CONFIG_DIR",
    "CLINE_DATA_DIR",
    "CLINE_DIR",
    "CLINE_SESSION_DATA_DIR",
    "CODEBUFF_DATA_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "COPILOT_OTEL_FILE_EXPORTER_PATH",
    "DSH_HOME",
    "FREEBUFF_DATA_DIR",
    "GEMINI_CLI_HOME",
    "GJC_CODING_AGENT_DIR",
    "GOOSE_PATH_ROOT",
    "GROK_HOME",
    "HERMES_HOME",
    "HINDSIGHT_HOME",
    "JCODE_HOME",
    "KIMCHI_CODING_AGENT_DIR",
    "KIMI_CODE_HOME",
    "LM_STUDIO_HOME",
    "LOCALAPPDATA",
    "MAVIS_DATA_DIR",
    "MINIMAX_DATA_DIR",
    "OPENCODE_DB",
    "ORCA_USER_DATA_PATH",
    "PRIME_AGENT_CODING_AGENT_DIR",
    "PRIME_AGENT_SESSION_DIR",
    "QODERCN_CONFIG_DIR",
    "QODER_CONFIG_DIR",
    "RAVEN_HOME",
    "REASONIX_HOME",
    "REASONIX_STATE_HOME",
    "SENPI_CODING_AGENT_DIR",
    "SENPI_CODING_AGENT_SESSION_DIR",
    "T3CODE_HOME",
    "TOKSCALE_CONFIG_DIR",
    "TOKSCALE_HEADLESS_DIR",
    "UNSLOTH_STUDIO_HOME",
    "VIBE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// Whether the environment or one of these paths leads to where the signed-in Windows user
/// keeps data, whatever USERPROFILE says.
pub(crate) fn personal<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> bool {
    let set = DATA_VARIABLES.into_iter().filter_map(nonblank_path);
    paths.into_iter().any(|path| own_data(path)) || set.into_iter().any(|path| own_data(&path))
}

/// The two folders of app data, wherever Windows has them.
#[cfg(windows)]
fn app_data(home: &Path, generated: Option<&Path>) -> [PathBuf; 2] {
    [
        (&FOLDERID_LocalAppData, "appdata/local"),
        (&FOLDERID_RoamingAppData, "appdata/roaming"),
    ]
    .map(|(id, usual)| {
        let moved = known_folder(id).map(|own| resolved(&own));
        let real = |own: &PathBuf| !generated.is_some_and(|root| own.starts_with(root));
        moved.filter(real).unwrap_or_else(|| home.join(usual))
    })
}

/// They are folders with a dot here. The variables that move them can lead to a generated profile.
#[cfg(all(desktop, not(windows)))]
fn app_data(home: &Path, _generated: Option<&Path>) -> [PathBuf; 2] {
    [
        crate::platform::LOCAL_FOLDER,
        crate::platform::ROAMING_FOLDER,
    ]
    .map(|usual| home.join(usual))
}

/// The home folder itself, its folders with a dot, and the app data without its Temp folder.
fn own_data(path: &Path) -> bool {
    let Some(home) = crate::platform::own_home().map(|home| resolved(&home)) else {
        return true;
    };
    let path = resolved(path);
    // Windows looks for the app data below USERPROFILE, which can be a generated profile.
    let generated = nonblank_path("USERPROFILE")
        .map(|profile| resolved(&profile))
        .filter(|profile| *profile != home);
    let app_data = app_data(&home, generated.as_deref());
    if path.starts_with(app_data[0].join("temp")) {
        return false;
    }
    let hidden = path.strip_prefix(&home).is_ok_and(|rest| {
        let first = rest.components().next();
        first.is_none_or(|name| name.as_os_str().as_encoded_bytes().starts_with(b"."))
    });
    hidden || app_data.iter().any(|own| path.starts_with(own))
}

/// The path as Windows knows it, in lower case. Its last folders may not exist yet.
fn resolved(path: &Path) -> PathBuf {
    let path = absolute(path).unwrap_or_else(|_| path.into());
    let known = path.ancestors().find_map(|known| {
        let rest = path.strip_prefix(known).ok()?;
        Some(known.canonicalize().ok()?.join(rest))
    });
    known
        .unwrap_or(path)
        .to_string_lossy()
        .to_lowercase()
        .into()
}

fn scanner_app_data(home: &Path) -> PathBuf {
    // An isolated scanner home has its own app data. The user's own can be redirected to a
    // different folder or drive.
    user_home()
        .is_some_and(|profile| same_folder(home, &profile))
        .then(roaming_app_data)
        .flatten()
        .unwrap_or_else(|| home.join(ROAMING_FOLDER))
}

fn desktop_roots(home: &Path, xdg: &Path) -> [(Tool, PathBuf); 10] {
    let cherry = scanner_app_data(home).join("CherryStudio");
    let lm_studio = nonblank_path("LM_STUDIO_HOME").unwrap_or_else(|| home.join(".lmstudio"));
    let unsloth =
        nonblank_path("UNSLOTH_STUDIO_HOME").unwrap_or_else(|| home.join(".unsloth/studio"));
    [
        (
            Tool::CherryStudio,
            cherry.join("Data/Agents/.claude/projects"),
        ),
        (Tool::CherryStudio, cherry.join(".claude/projects")),
        (Tool::CherryStudio, cherry.join("Data/cherrystudio.sqlite")),
        (
            Tool::CherryStudio,
            cherry.join("Data/cherrystudio.sqlite-wal"),
        ),
        (Tool::LmStudio, lm_studio.join("server-logs")),
        (Tool::Mimo, xdg.join("mimocode")),
        (
            Tool::Mimo,
            home.join("Library/Application Support/orca/mimocode-hooks/shared/data"),
        ),
        (Tool::Muse, xdg.join("muse/sessions")),
        (Tool::Unsloth, unsloth.join("studio.db")),
        (Tool::Unsloth, unsloth.join("studio.db-wal")),
    ]
}

pub(crate) fn buddy_roots(home: &Path) -> [(Tool, PathBuf); 3] {
    [
        (Tool::CodeBuddy, home.join(".codebuddy/projects")),
        (Tool::WorkBuddy, home.join(".workbuddy-ai/projects")),
        (Tool::WorkBuddy, home.join(".workbuddy/projects")),
    ]
}

pub(crate) fn codebuddy_extension_roots(home: &Path) -> impl Iterator<Item = PathBuf> {
    let default = home.join("AppData/Local/CodeBuddyExtension/Data");
    let local = nonblank_path(LOCAL_VARIABLE).unwrap_or_else(|| home.join(LOCAL_FOLDER));
    let own = Some(local.join("CodeBuddyExtension/Data")).filter(|path| path != &default);
    std::iter::once(default).chain(own)
}

fn regional_roots(home: &Path) -> Vec<(Tool, PathBuf)> {
    let qoder = nonblank_path("QODER_CONFIG_DIR")
        .unwrap_or_else(|| home.join(".qoder"))
        .join("projects");
    let qoder_cn = nonblank_path("TOKEN_MONITOR_QODER_CN_PROJECTS_PATH")
        .or_else(|| nonblank_path("QODERCN_CONFIG_DIR").map(|base| base.join("projects")))
        .unwrap_or_else(|| home.join(".qoder-cn/projects"));
    let mut roots = vec![
        (Tool::Qoder, qoder),
        (Tool::QoderCn, qoder_cn),
        (Tool::Zcode, home.join(".zcode/projects")),
        (Tool::Zcode, home.join(".zcode/cli/db/db.sqlite")),
        (Tool::Zcode, home.join(".zcode/cli/db/db.sqlite-wal")),
    ];
    roots.extend(buddy_roots(home));
    roots.extend(owned(Tool::CodeBuddy, codebuddy_extension_roots(home)));
    for base in [home.join(".workbuddy-ai"), home.join(".workbuddy")] {
        let paths = ["workbuddy.db", "workbuddy.db-wal"].map(|name| base.join(name));
        roots.extend(owned(Tool::WorkBuddy, paths));
    }
    for base in [home.join(".proma"), home.join(".proma-dev")] {
        let paths = [
            "agent-sessions",
            "sdk-config/sessions",
            "sdk-config/projects",
        ]
        .map(|name| base.join(name));
        roots.extend(owned(Tool::Proma, paths));
    }
    // Elsewhere the reference app leaves the logs of VS Code alone, because they are so many.
    let logs = [home.join("AppData/Roaming")]
        .into_iter()
        .chain(roaming_app_data());
    for base in logs.filter(|_| cfg!(windows)) {
        let paths = ["CodeBuddy CN/logs", CODE_LOGS].map(|name| base.join(name));
        roots.extend(owned(Tool::CodeBuddy, paths));
    }
    for base in [home.join("AppData/Local")]
        .into_iter()
        .chain(local_app_data())
    {
        let logs = base.join("CodeBuddyExtension/Logs");
        let paths = ["CodeBuddyIDE", "VSCode"].map(|name| logs.join(name));
        roots.extend(owned(Tool::CodeBuddy, paths));
    }
    if cfg!(not(target_os = "linux")) {
        let data = scanner_app_data(home);
        let paths = ["catpaw-moon", "catpaw-overseas"].map(|name| data.join(name));
        roots.extend(owned(Tool::CatPaw, paths));
    }
    roots
}

/// Kimi's own app, which Linux doesn't have.
const KIMI_DESKTOP: &str = if cfg!(target_os = "macos") {
    "Library/Application Support/kimi-desktop"
} else {
    "AppData/Roaming/kimi-desktop"
};

fn cli_roots(home: &Path, xdg: &Path) -> Vec<(Tool, PathBuf)> {
    let gemini = nonblank_path("GEMINI_CLI_HOME").unwrap_or_else(|| home.join(".gemini"));
    let grok = nonblank_path("GROK_HOME").unwrap_or_else(|| home.join(".grok"));
    let kimi = nonblank_path("KIMI_CODE_HOME").unwrap_or_else(|| home.join(".kimi-code"));
    let desktop = home.join(KIMI_DESKTOP).join("daimon-share");
    const WORK: &str = "daimon/runtime/kimi-code/home/sessions";
    let mut roots = vec![
        (Tool::Gemini, gemini.join("tmp")),
        (Tool::Amp, xdg.join("amp/threads")),
        (Tool::Droid, home.join(".factory/sessions")),
        (Tool::Qwen, home.join(".qwen/projects")),
        (Tool::Grok, grok.join("sessions")),
        (Tool::Grok, grok.join("logs/unified.jsonl")),
        (Tool::Grok, grok.join("agent-host/sessions")),
        (Tool::Kimi, home.join(".kimi/sessions")),
        (Tool::Kimi, kimi.join("sessions")),
        (Tool::Kimi, desktop.join(WORK)),
    ];
    let storage = env_path("APPDATA").map(|path| path.join("kimi-desktop/daimon-storage.json"));
    roots.extend(owned(Tool::Kimi, storage));
    roots
}

fn kimi_work_root() -> Option<PathBuf> {
    let desktop = env_path("APPDATA")?.join("kimi-desktop");
    let share = read_kimi_share(&desktop.join("daimon-storage.json"))
        .unwrap_or_else(|| desktop.join("daimon-share"));
    absolute(share.join("daimon/runtime/kimi-code/home/sessions")).ok()
}

fn read_kimi_share(config: &Path) -> Option<PathBuf> {
    let mut bytes = Vec::new();
    std::fs::File::open(config)
        .ok()?
        .take(128 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let path = record.get("shareDir")?.as_str()?;
    (!path.trim().is_empty()).then(|| PathBuf::from(path))
}

fn antigravity_transcript_roots(roots: Vec<PathBuf>) -> impl Iterator<Item = (Tool, PathBuf)> {
    let mut seen = BTreeSet::new();
    roots
        .into_iter()
        .filter(move |root| seen.insert(root.clone()))
        .flat_map(|root| {
            ["conversations", "brain"].map(|name| (Tool::Antigravity, root.join(name)))
        })
}

fn ide_roots(home: &Path, xdg: &Path) -> Vec<(Tool, PathBuf)> {
    let roaming = env_path("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
    let local = env_path("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
    let vscode = [
        roaming.join("Code/User"),
        home.join("AppData/Roaming/Code/User"),
        home.join(".config/Code/User"),
        home.join("Library/Application Support/Code/User"),
    ];
    let copilot = nonblank_path("COPILOT_HOME").unwrap_or_else(|| home.join(".copilot"));
    let mut roots = vec![
        (Tool::Copilot, copilot.join("otel")),
        (Tool::Copilot, copilot.join("session-state")),
        (Tool::Kiro, home.join(".kiro/sessions")),
    ];
    for base in &vscode {
        let paths = ["workspaceStorage", "globalStorage/emptyWindowChatSessions"];
        roots.extend(owned(Tool::Copilot, paths.map(|name| base.join(name))));
    }
    for base in vscode
        .into_iter()
        .map(|path| path.join("globalStorage"))
        .chain([home.join(".vscode-server/data/User/globalStorage")])
    {
        roots.extend([
            (Tool::Cline, base.join("saoudrizwan.claude-dev/tasks")),
            (Tool::Kilo, base.join("kilocode.kilo-code/tasks")),
        ]);
    }
    let cline = nonblank_path("CLINE_SESSION_DATA_DIR")
        .or_else(|| nonblank_path("CLINE_DATA_DIR").map(|path| path.join("sessions")))
        .or_else(|| nonblank_path("CLINE_DIR").map(|path| path.join("data/sessions")))
        .unwrap_or_else(|| home.join(".cline/data/sessions"));
    roots.push((Tool::Cline, cline));
    let gemini = home.join(".gemini");
    let own = nonblank_path("GEMINI_CLI_HOME").filter(|own| !same_folder(own, &gemini));
    let command_line = own.as_ref().unwrap_or(&gemini);
    let mut antigravity: Vec<_> = ["ANTIGRAVITY_HOME", "ANTIGRAVITY_DATA_DIR"]
        .into_iter()
        .filter_map(nonblank_path)
        .collect();
    antigravity.extend(["antigravity-cli", "antigravity-acp"].map(|app| command_line.join(app)));
    for gemini in std::iter::once(&gemini).chain(&own) {
        let apps = [
            "antigravity",
            "antigravity-ide",
            "antigravity-insiders",
            "antigravity-backup",
        ];
        antigravity.extend(apps.map(|app| gemini.join(app)));
    }
    roots.extend(antigravity_transcript_roots(antigravity));
    let exporter = env::var("COPILOT_OTEL_FILE_EXPORTER_PATH")
        .ok()
        .map(|path| PathBuf::from(path.trim()))
        .filter(|path| !path.as_os_str().is_empty());
    roots.extend(owned(Tool::Copilot, exporter));
    let zed_xdg = xdg.join("zed/threads/threads.db");
    let zed_native = (!(path_is_available(&zed_xdg) && zed_xdg.is_file()))
        .then(local_app_data)
        .flatten()
        .map(|root| root.join("Zed/threads/threads.db"));
    let macos = home.join("Library/Application Support");
    for (tool, path) in [
        (Tool::Copilot, copilot.join("data.db")),
        (Tool::Copilot, copilot.join("session-store.db")),
        (Tool::Kilo, xdg.join("kilo/kilo.db")),
        (Tool::Zed, zed_xdg),
        (Tool::Zed, local.join("Zed/threads/threads.db")),
        (Tool::Zed, macos.join("Zed/threads/threads.db")),
        (Tool::Kiro, home.join(".local/share/kiro-cli/data.sqlite3")),
        (Tool::Kiro, macos.join("kiro-cli/data.sqlite3")),
    ]
    .into_iter()
    .chain(owned(Tool::Zed, zed_native))
    {
        let mut wal = path.as_os_str().to_os_string();
        wal.push("-wal");
        roots.extend([(tool, path), (tool, PathBuf::from(wal))]);
    }
    roots
}

pub(super) fn relevant_change(root: &Path, path: &Path) -> bool {
    if root.starts_with(path) {
        return true;
    }
    #[cfg(windows)]
    if super::watch_fallback::database_wal(root).as_deref() == Some(path) {
        return true;
    }
    if root
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(minimax_profile)
    {
        if root.parent() == path.parent()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(minimax_profile)
        {
            return true;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            return false;
        };
        let sessions = Path::new("v2/sessions");
        return relative.starts_with(sessions) || sessions.starts_with(relative);
    }
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if root.ends_with(ORCA_OPENCODE) {
        let mut parts = relative.iter().skip(1);
        return ["data", "opencode"]
            .into_iter()
            .all(|folder| parts.next().is_some_and(|part| part == folder));
    }
    // Antigravity keeps pictures and notes beside its transcripts.
    let hosts_agents = ANTIGRAVITY_HOSTS.iter().any(|name| root.ends_with(name));
    if hosts_agents || root.ends_with("brain") {
        return relative.ends_with(".system_generated/logs/transcript.jsonl")
            || hosts_agents && relative.iter().any(|part| part == "conversations");
    }
    if root.ends_with(CODE_LOGS) || root.ends_with("CodeBuddy CN/logs") {
        return relative
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
            && relative
                .iter()
                .any(|part| part.eq_ignore_ascii_case("Tencent-Cloud.coding-copilot"));
    }
    if CLAUDE_DESKTOP_SESSIONS
        .iter()
        .any(|name| root.ends_with(Path::new("Claude").join(name)))
    {
        let mut parts = relative
            .iter()
            .skip_while(|part| *part != ".claude")
            .skip(1);
        return parts
            .next()
            .is_some_and(|part| part == "projects" || part == "transcripts");
    }
    if root.ends_with("catpaw-moon") || root.ends_with("catpaw-overseas") {
        return relative.components().count() == 1
            && relative
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("catpaw-memory-")
                        && (name.ends_with(".db") || name.ends_with(".db-wal"))
                });
    }
    if root.ends_with(".kiro/sessions") && relative.iter().next().is_some_and(|part| part != "cli")
    {
        let mut in_session = false;
        for part in relative.iter() {
            if in_session && part == "snapshots" {
                return false;
            }
            in_session = part.to_str().is_some_and(|name| name.starts_with("sess_"));
        }
    }
    if !root
        .file_name()
        .is_some_and(|name| name == "workspaceStorage")
    {
        return true;
    }
    let mut parts = relative.iter();
    parts
        .nth(1)
        .is_none_or(|part| part == "chatSessions" || part == "workspace.json")
}

pub(super) fn has_cursor_exports(root: PathBuf) -> io::Result<bool> {
    let mut folders = vec![root];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if entry.file_type()?.is_dir() {
                if !name.eq_ignore_ascii_case("archive") {
                    folders.push(entry.path());
                }
            } else if name.to_str().is_some_and(|name| {
                name.starts_with("usage.")
                    && !name.starts_with("usage.backup")
                    && (name.ends_with(".json") || name.ends_with(".csv"))
            }) && entry.path().is_file()
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_reads_only_transcript_folders_from_explicit_roots() {
        let home = PathBuf::from("fixture-antigravity");
        let data = PathBuf::from("fixture-data");
        let roots = antigravity_transcript_roots(vec![home.clone(), data.clone(), home.clone()]);
        assert_eq!(
            roots.collect::<Vec<_>>(),
            [
                (Tool::Antigravity, home.join("conversations")),
                (Tool::Antigravity, home.join("brain")),
                (Tool::Antigravity, data.join("conversations")),
                (Tool::Antigravity, data.join("brain")),
            ]
        );
    }
    use notify::{RecursiveMode, Watcher};
    use std::collections::BTreeSet;
    use std::fs;

    /// The tools of this system. CatPaw doesn't run on Linux.
    fn tools() -> impl Iterator<Item = Tool> {
        let here = |tool: &Tool| !cfg!(target_os = "linux") || *tool != Tool::CatPaw;
        Tool::ALL.into_iter().filter(here)
    }

    #[test]
    fn every_tool_has_a_known_source() {
        let folder = tempfile::tempdir().unwrap();
        let config = Config::fixture(folder.path());
        let known: BTreeSet<_> = known_roots(&config, &RunningDistributions::default())
            .map(|(tool, _)| tool)
            .collect();
        let missing = tools().filter(|tool| !known.contains(tool));
        // Cursor has only its exports.
        assert_eq!(missing.collect::<Vec<_>>(), [Tool::Cursor]);

        let found = |tool| {
            tool_sources(&config)[&tool]
                .iter()
                .any(|source| source.exists)
        };
        assert!(!found(Tool::Cursor));
        fs::create_dir_all(&config.cursor_cache).unwrap();
        fs::write(config.cursor_cache.join("usage.json"), "[]").unwrap();
        fs::create_dir_all(config.scanner_home.join(".pi/agent/sessions")).unwrap();
        assert!(found(Tool::Cursor) && found(Tool::Pi));
    }

    #[cfg(windows)]
    #[test]
    fn opencode_is_not_looked_for_in_a_stopped_distribution() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("opencode");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("opencode.db"), "").unwrap();
        let found = |running| opencode_databases_in(&folder, &running).len();
        assert_eq!(found(RunningDistributions::default()), 1);
        assert_eq!(found(RunningDistributions::without(home.path())), 0);
    }

    #[cfg(windows)]
    #[test]
    fn only_the_data_of_the_windows_user_is_personal() {
        let made = tempfile::tempdir().unwrap();
        let own = user_home().unwrap();
        let local = own.join("AppData/Local");
        for path in [
            own.clone(),
            own.to_string_lossy().to_uppercase().into(),
            own.join(".codex"),
            own.join(".local/share/opencode/opencode.db"),
            own.join("missing/../.claude"),
            local.join("TokenMonitorRust/tokscale"),
            own.join("AppData/Roaming"),
        ] {
            assert!(own_data(&path), "{path:?}");
        }
        for path in [
            made.path().join("home/.codex"),
            local.join("Temp/generated/local"),
            own.join("Projects/target/.codex"),
            r"C:\generated\AppData\Local".into(),
        ] {
            assert!(!own_data(&path), "{path:?}");
        }
    }

    #[test]
    fn the_folders_of_agents_in_other_apps_are_watched() {
        let home = &absolute("/generated").unwrap();
        let orca = home.join(ROAMING_FOLDER).join("orca");
        let mut config = Config::fixture(home);
        config.scanner_home.clone_from(home);
        let mut roots = watch_roots(&config);
        roots.extend(changing_watch_roots(&config));
        let wakes = |path: &str| {
            let path = match path.strip_prefix("orca/") {
                Some(path) => orca.join(path),
                None => home.join(path),
            };
            roots.iter().any(|root| relevant_change(root, &path))
        };
        const TRANSCRIPT: &str = ".system_generated/logs/transcript.jsonl";
        for path in [
            ".copilot/session-state/one/events.jsonl",
            ".gemini/antigravity-insiders/conversations/one.db",
            ".gemini/antigravity-ide/conversations/one.db-wal",
            &format!(".gemini/antigravity/brain/one/{TRANSCRIPT}"),
            ".gemini/antigravity-acp/conversations/one.db",
            "orca/agy-sessions/agent/conversations/one.db",
            &format!("orca/antigravity-chat/agent/brain/one/{TRANSCRIPT}"),
            ".t3/userdata/providers/antigravity/one/antigravity-acp/conversations/one.db",
            "orca/managed-data-accounts/opencode/one/data/opencode/opencode.db-wal",
            ".grok/agent-host/sessions/one/usage.json",
            ".raven/telemetry/usage-2026-12-01.jsonl",
            ".augment/sessions/one.json",
        ] {
            assert!(wakes(path), "{path}");
        }
        for path in [
            ".gemini/antigravity/brain/one/picture.png",
            "orca/agy-sessions/agent/brain/one/plan.md",
            "orca/managed-data-accounts/opencode/one/data/other/file",
            "orca/logs/main.log",
        ] {
            assert!(!wakes(path), "{path}");
        }
    }

    #[test]
    fn opencode_accounts_in_orca_are_read_too() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join(".local/share/opencode");
        let orca = home
            .path()
            .join(ROAMING_FOLDER)
            .join("orca")
            .join(ORCA_OPENCODE);
        let accounts = ["one", "two"].map(|id| orca.join(id).join("data/opencode"));
        for folder in accounts.iter().chain([&own]) {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("opencode.db"), "").unwrap();
        }
        let found = |running| opencode_databases(home.path(), &running);
        let running = found(RunningDistributions::default());
        assert!(
            accounts
                .iter()
                .all(|folder| running.contains(&folder.join("opencode.db")))
        );
        #[cfg(windows)]
        assert_eq!(
            found(RunningDistributions::without(home.path())),
            [""; 0].map(PathBuf::from)
        );
    }

    #[test]
    fn a_vs_code_folder_counts_once_it_holds_chats() {
        let folder = tempfile::tempdir().unwrap();
        let storage = folder.path().join("workspaceStorage");
        fs::create_dir_all(storage.join("one")).unwrap();
        assert!(!holds_sessions(&storage));
        fs::create_dir_all(storage.join("two/chatSessions")).unwrap();
        assert!(holds_sessions(&storage));
        let logs = folder.path().join(CODE_LOGS);
        fs::create_dir_all(&logs).unwrap();
        assert!(!holds_sessions(&logs));
        assert!(holds_sessions(logs.parent().unwrap()));
    }

    #[cfg(windows)]
    #[test]
    fn a_stopped_distribution_is_never_opened_to_look_for_tools() {
        let folder = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(folder.path());
        let stopped = PathBuf::from(r"\\wsl.localhost\Stopped\home\test\zed");
        let started = PathBuf::from(r"\\wsl$\Started\home\test\qwen");
        config.extra_roots = [
            (Tool::Zed, vec![stopped.clone()]),
            (Tool::Qwen, vec![started.clone()]),
        ]
        .into();
        config.cursor_cache.clone_from(&stopped);
        config.amp_exports.clone_from(&stopped);
        let opened = std::cell::RefCell::new(Vec::new());
        let sources = find_sources(
            &config,
            &RunningDistributions::fixture(&["Started"]),
            |path| {
                opened.borrow_mut().push(path.to_owned());
                path == started || path == stopped
            },
        );
        let mut found = sources.into_values().flatten();
        let found = found.find(|source| source.exists).map(|source| source.path);
        assert_eq!(found, Some(started.clone()));
        assert!(!opened.borrow().contains(&stopped));
    }

    #[test]
    fn cc_mirror_transcripts_are_watched_through_links() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let elsewhere = home.join("elsewhere");
        let logs = elsewhere.join("config/projects/generated");
        let own = home.join(".cc-mirror/own");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(&own).unwrap();
        fs::write(elsewhere.join("variant.json"), "{}").unwrap();
        fs::write(own.join("variant.json"), r#"{"configDir": "~/named"}"#).unwrap();
        let link = home.join(".cc-mirror").join("linked");
        crate::platform::testing::link_folder(&elsewhere, &link);

        let mut config = Config::fixture(home);
        config.scanner_home = home.to_owned();
        let roots = changing_watch_roots(&config);
        let watched = |path: &Path| roots.iter().any(|root| relevant_change(root, path));
        assert!(watched(&home.join("named/projects/p/session.jsonl")));
        assert!(!watched(&own.join("node_modules/package.json")));
        assert!(!watched(&link.join("config/history.jsonl")));

        let linked = link.join("config").join("projects");
        assert!(roots.contains(&linked), "{roots:?}");
        let (send, events) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(send).unwrap();
        watcher.watch(&linked, RecursiveMode::Recursive).unwrap();
        fs::write(logs.join("session.jsonl"), "{}\n").unwrap();
        let event = events.recv_timeout(std::time::Duration::from_secs(60));
        assert!(
            event
                .unwrap()
                .unwrap()
                .paths
                .iter()
                .any(|path| watched(path))
        );
    }

    #[test]
    fn only_tracked_tools_wake_the_collector() {
        let folder = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(folder.path());
        let watched = |config: &Config| {
            let mut roots: BTreeSet<_> = watch_roots(config).into_iter().collect();
            roots.extend(changing_watch_roots(config));
            roots.extend(super::super::agent_sources::roots(config).watch_paths());
            roots
        };
        config.untracked.clear();
        let all = watched(&config);
        for tool in tools() {
            config.untracked = [tool].into();
            let rest = watched(&config);
            assert!(rest.is_subset(&all) && rest.len() < all.len(), "{tool:?}");
            config.untracked = Tool::ALL
                .into_iter()
                .filter(|&other| other != tool)
                .collect();
            let own = watched(&config);
            assert!(own.is_disjoint(&rest), "{tool:?}");
            assert_eq!(own.len() + rest.len(), all.len(), "{tool:?}");
        }
        config.untracked = Tool::ALL.into();
        assert!(watched(&config).is_empty());
        // Tracking the tools again adds their folders back.
        config.untracked.clear();
        assert_eq!(watched(&config), all);
    }

    #[test]
    fn claude_desktop_changes_count_only_where_the_scanner_reads() {
        let home = &absolute("/generated").unwrap();
        let mut config = Config::fixture(home);
        config.scanner_home.clone_from(home);
        let roots = watch_roots(&config);
        let relevant = |path: &str| {
            let path = home.join(ROAMING_FOLDER).join("Claude").join(path);
            roots.iter().any(|root| relevant_change(root, &path))
        };
        for path in [
            "local-agent-mode-sessions/a/b/.claude/projects/p/session.jsonl",
            "claude-code-sessions/a/.claude/transcripts/session.jsonl",
            "IndexedDB/https_claude.ai_0.indexeddb.leveldb/000003.log",
            "IndexedDB/https_claude.ai_0.indexeddb.blob/1/00/1",
        ] {
            assert!(relevant(path), "{path}");
        }
        for path in [
            "claude-code-sessions/a/b/local_1.json",
            "claude-code-sessions/a/.claude/settings.json",
            "IndexedDB/another-site.indexeddb.leveldb/000003.log",
            "Preferences",
            "logs/main.log",
        ] {
            assert!(!relevant(path), "{path}");
        }
    }
}
