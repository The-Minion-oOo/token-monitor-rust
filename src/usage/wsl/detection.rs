//! What the WSL detection panel in Collection settings shows.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use super::{Mount, Roots, homes, installed, list_distros, safe_dir, sources};
use crate::transcripts::WSL_STOPPED;
use crate::usage::{Config, Tool, add_wsl_copies, run_scanner};

/// Folders that show a tool is installed before it has saved any usage.
const MARKERS: &[(Tool, &str)] = &[
    (Tool::OpenCode, ".local/share/opencode"),
    (Tool::Hermes, ".hermes"),
    (Tool::Copilot, ".copilot/session-state"),
    (
        Tool::Copilot,
        ".config/Code/User/globalStorage/emptyWindowChatSessions",
    ),
    (Tool::Senpi, ".omo/agent/projects"),
    (Tool::Senpi, ".omo/senpi-task"),
    (Tool::Zcode, ".zcode/cli/db"),
    (Tool::WorkBuddy, ".workbuddy"),
    (Tool::WorkBuddy, ".workbuddy-ai"),
    (Tool::Devin, ".local/share/devin/cli/sessions"),
    (Tool::Mcode, ".minimax/v2/sessions"),
    (Tool::Mcode, ".mavis/v2/sessions"),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Disabled,
    NotInstalled,
    NotRunning,
    NoData,
    Active,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::NotInstalled => "Not installed",
            Self::NotRunning => "WSL not running",
            Self::NoData => "No data detected",
            Self::Active => "Active",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Distribution {
    pub name: String,
    pub running: bool,
}

impl Distribution {
    /// Why this distribution isn't being read, if it isn't.
    pub fn message(&self) -> Option<&'static str> {
        (!self.running).then_some(WSL_STOPPED)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DetectedTool {
    pub tool: Tool,
    pub has_data: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Detection {
    pub state: State,
    pub distributions: Vec<Distribution>,
    pub tools: Vec<DetectedTool>,
}

impl Detection {
    fn empty(state: State) -> Self {
        Self {
            state,
            distributions: Vec::new(),
            tools: Vec::new(),
        }
    }
}

/// Lists WSL distributions and the tools found in the running ones. It scans their
/// usage, so call it from a worker. Stopped distributions are listed but never opened.
pub fn detect(config: &Config, cancelled: &impl Fn() -> bool) -> Result<Detection, &'static str> {
    if !config.scan_wsl {
        return Ok(Detection::empty(State::Disabled));
    }
    if !installed() {
        return Ok(Detection::empty(State::NotInstalled));
    }
    describe(config, list_distros(&["--list", "--quiet"]), cancelled)
}

pub(super) fn describe(
    config: &Config,
    names: Vec<String>,
    cancelled: &impl Fn() -> bool,
) -> Result<Detection, &'static str> {
    let mounts = config.wsl_sources.running();
    let is_running = |name: &str| -> bool {
        mounts
            .iter()
            .any(|mount| mount.name.eq_ignore_ascii_case(name))
    };
    let distributions = names
        .into_iter()
        .map(|name| Distribution {
            running: is_running(&name),
            name,
        })
        .collect();
    let mut detection = Detection {
        distributions,
        ..Detection::empty(State::NotRunning)
    };
    if mounts.is_empty() {
        return Ok(detection);
    }
    let roots = config.wsl_sources.read(&config.cache, cancelled);
    let with_data = tools_with_data(config, &roots, cancelled)?;
    let mut found = installed_tools(&mounts);
    found.extend(roots.scan_paths().map(|(tool, _)| tool));
    found.extend(roots.snapshots.iter().flat_map(|copy| copy.tools()));
    found.extend(&with_data);
    detection.tools = found
        .into_iter()
        .map(|tool| DetectedTool {
            tool,
            has_data: with_data.contains(&tool),
        })
        .collect();
    detection.state = if with_data.is_empty() {
        State::NoData
    } else {
        State::Active
    };
    Ok(detection)
}

fn installed_tools(mounts: &[Mount]) -> BTreeSet<Tool> {
    let is_folder = |home: &Path, path: &str| {
        let mut folder = home.to_owned();
        path.split('/').all(|part| {
            folder.push(part);
            safe_dir(&folder)
        })
    };
    let session_folders = sources::all()
        .iter()
        .filter(|source| source.only_sessions())
        .map(|source| (source.tool, source.root.as_str()));
    let markers: Vec<_> = MARKERS.iter().copied().chain(session_folders).collect();
    mounts
        .iter()
        .flat_map(|mount| homes(mount.path.clone()))
        .flat_map(|home| {
            markers
                .iter()
                .filter(|(_, path)| is_folder(&home, path))
                .map(|&(tool, _)| tool)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Scans only the WSL folders, with an empty home in place of this computer's.
fn tools_with_data(
    config: &Config,
    roots: &Roots,
    cancelled: &impl Fn() -> bool,
) -> Result<BTreeSet<Tool>, &'static str> {
    let empty = tempfile::tempdir().map_err(|_| "Could not prepare the WSL check.")?;
    let path = || empty.path().to_owned();
    let config = Config {
        cache: path(),
        home: path(),
        scanner_home: path(),
        codex_home: path(),
        claude_home: path(),
        extra_roots: Default::default(),
        ..config.clone()
    };
    let arguments = [
        "--offline",
        "--json",
        "--group-by",
        "client,model",
        "--no-spinner",
    ]
    .map(std::ffi::OsString::from);
    let clients: BTreeSet<_> = roots
        .scan_paths()
        .map(|(tool, _)| sources::folder_client(tool))
        .collect();
    let mut report = br#"{"groupBy":"client,model","entries":[]}"#.to_vec();
    if !clients.is_empty() {
        let clients = clients.into_iter().collect::<Vec<_>>().join(",");
        let mut command = Command::new(&config.scanner);
        command.args(&arguments).args(["--client", &clients]);
        // App-data folders and tool variables would add this computer's own usage.
        command.env_clear();
        command.envs(std::env::vars_os().filter(|(name, _)| {
            ["SystemRoot", "ComSpec"]
                .iter()
                .any(|keep| name.eq_ignore_ascii_case(keep))
        }));
        for name in ["APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
            command.env(name, empty.path());
        }
        report = run_scanner(&config, command, roots, cancelled)?;
    }
    let report = add_wsl_copies(&config, &arguments, roots, report, cancelled)?;
    let report: crate::usage::Report = serde_json::from_slice(&report)
        .map_err(|_| "The scanner returned unreadable WSL usage.")?;
    let mut tools = BTreeSet::new();
    for row in &report.entries {
        if row.tokens()?.total() > 0 {
            tools.insert(row.client);
        }
    }
    Ok(tools)
}
