//! What the WSL detection panel in Collection settings shows.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use super::{NoAnswer, Roots, installed, list, safe_folder, sources};
use crate::usage::{Config, REPORT_LIMIT, Tool, run_scanner};

const NO_ANSWER: &str = "WSL didn't answer.";
/// The collector hasn't made its first copies.
pub(crate) const NOT_READ: &str = "WSL usage hasn't been read yet.";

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
            Self::Active => "Detecting",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Distribution {
    pub name: String,
    pub running: bool,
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

/// Lists WSL distributions and the tools found in the running ones. It uses the copies
/// that the collector already made, and scans them, so call it from a worker. `config`
/// must be a clone of the collector's own. `Settings::config` makes new, empty sources.
/// Stopped distributions are listed but never opened.
pub fn detect(config: &Config, cancelled: &impl Fn() -> bool) -> Result<Detection, &'static str> {
    if !config.scan_wsl {
        return Ok(Detection::empty(State::Disabled));
    }
    if !installed() {
        return Ok(Detection::empty(State::NotInstalled));
    }
    let names = list(&["--list", "--quiet"]).map_err(|NoAnswer| NO_ANSWER)?;
    describe(config, names, cancelled)
}

pub(super) fn describe(
    config: &Config,
    names: Vec<String>,
    cancelled: &impl Fn() -> bool,
) -> Result<Detection, &'static str> {
    let running = || config.wsl_sources.running().map_err(|NoAnswer| NO_ANSWER);
    let mounts = running()?;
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
    let (_, homes, roots) = config
        .wsl_sources
        .current()
        .filter(|(read, ..)| *read == mounts)
        .ok_or(NOT_READ)?;
    let with_data = tools_with_data(config, &roots, cancelled)?;
    let mut found: BTreeSet<_> = roots.scan_paths().map(|(tool, _)| tool).collect();
    found.extend(roots.copies.iter().flat_map(|copy| &copy.snapshot.tools));
    for home in homes {
        if cancelled() || running()? != mounts {
            return Err("WSL stopped during the check.");
        }
        found.extend(installed_tools(&home));
    }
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

fn installed_tools(home: &Path) -> impl Iterator<Item = Tool> {
    let session_folders = sources::all()
        .iter()
        .filter(|source| source.dedicated)
        .map(|source| (source.tool, source.root.as_str()));
    MARKERS
        .iter()
        .copied()
        .chain(session_folders)
        .filter(|(_, path)| safe_folder(home, path).is_some())
        .map(|(tool, _)| tool)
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
        tokscale_inputs: Default::default(),
        home: path(),
        scanner_home: path(),
        codex_home: path(),
        claude_home: path(),
        extra_roots: Default::default(),
        left_out: Default::default(),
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
    let mut roots = roots.clone();
    for copy in &mut roots.copies {
        copy.reports = copy.checks.clone();
    }
    for home in &mut roots.homes {
        home.reports = Default::default();
    }
    let report = super::add_homes(
        &config,
        &arguments,
        &roots,
        report,
        REPORT_LIMIT,
        cancelled,
        crate::usage::ScanMode::Normal,
    )?;
    let report: crate::usage::Report = serde_json::from_slice(&report)
        .map_err(|_| "The scanner returned unreadable WSL usage.")?;
    let mut tools = BTreeSet::new();
    for row in &report.entries {
        if row.tokens()?.total() > 0 {
            tools.insert(row.client.tool);
        }
    }
    Ok(tools)
}
