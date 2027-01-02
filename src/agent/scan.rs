use crate::hub_wire::{
    local_zone, model_period, name_tracked, period_windows, rolling_history, scanned_history,
};
use crate::scanner_report::{
    Counters, Graph, GraphCoverage, LeftOut, ModelReport, Outline, Rows, ScannerClient,
    ScannerModelReport, ScannerRow, SessionTime, Tokens, Tool, WholeReports, WindowBatch,
    read_model_report_with_coverage,
};
use crate::this_system::{os, platform};
use chrono::{Datelike, Local, NaiveDate, SecondsFormat, Utc};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

#[path = "scan_projects.rs"]
mod projects;
#[path = "scan_sessions.rs"]
pub(super) mod shared_sessions;

const MAX_REPORT_BYTES: u64 = 24 * 1024 * 1024;
const SCAN_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_SAFE_TOKENS: u64 = (1 << 53) - 1;
const MAX_CURSOR_CACHE_BYTES: u64 = 128 * 1024 * 1024;
const ENVIRONMENT: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "SYSTEMROOT",
    "WINDIR",
    "APPDATA",
    "LOCALAPPDATA",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "HERMES_HOME",
    "GEMINI_CLI_HOME",
    "ANTIGRAVITY_HOME",
    "ANTIGRAVITY_DATA_DIR",
    "CODEBUFF_DATA_DIR",
    "COPILOT_HOME",
    "GJC_CODING_AGENT_DIR",
    "GROK_HOME",
    "JCODE_HOME",
    "SENPI_CODING_AGENT_DIR",
    "KIMCHI_CODING_AGENT_DIR",
    "PRIME_AGENT_CODING_AGENT_DIR",
    "FREEBUFF_DATA_DIR",
    "DSH_HOME",
    "LM_STUDIO_HOME",
    "UNSLOTH_STUDIO_HOME",
    "HINDSIGHT_HOME",
    "VIBE_HOME",
    "BB_DATA_DIR",
    "ORCA_USER_DATA_PATH",
    "QODER_CONFIG_DIR",
    "RAVEN_HOME",
    "REASONIX_HOME",
    "REASONIX_STATE_HOME",
    "T3CODE_HOME",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
];

pub(super) fn stage_cursor_cache(source: &Path, target: &Path) -> io::Result<()> {
    let source = source.join("cursor-cache");
    let target = target.join("cursor-cache");
    let mut available = MAX_CURSOR_CACHE_BYTES;
    if !fs::symlink_metadata(&source).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The selected agent state directory has no Cursor cache.",
        ));
    }
    fs::create_dir_all(&target)?;
    for subdir in ["", "archive"] {
        let from = source.join(subdir);
        if !fs::symlink_metadata(&from).is_ok_and(|metadata| metadata.is_dir()) {
            continue;
        }
        let to = target.join(subdir);
        fs::create_dir_all(&to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let name = entry.file_name();
            if !entry.file_type()?.is_file()
                || !name.to_str().is_some_and(|name| {
                    name.starts_with("usage") && (name.ends_with(".json") || name.ends_with(".csv"))
                })
            {
                continue;
            }
            let file = fs::File::open(entry.path())?;
            let copied = io::copy(
                &mut io::Read::take(file, available + 1),
                &mut fs::File::create(to.join(name))?,
            )?;
            available = available.checked_sub(copied).ok_or_else(|| {
                io::Error::other("The Cursor cache is too large to stage for a dry run.")
            })?;
        }
    }
    Ok(())
}

/// How many of the latest sessions are kept.
const LATEST: usize = 3;

/// A scan with everything that a dashboard shows.
pub(super) struct Overview {
    pub(super) partial: bool,
    pub(super) reports: [ModelReport; 3],
    pub(super) graph: Option<Graph>,
    pub(super) graph_matched: bool,
    pub(super) sessions: Option<[Vec<SessionUse>; 3]>,
    /// Those of today and this month for a Hub.
    pub(super) shared: Option<[Vec<(String, Value)>; 2]>,
}

/// The usage of one session. Its title, its folder and its ID stay out.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SessionUse {
    pub(super) tool: Tool,
    /// The one that used the most, and how many there are.
    pub(super) model: String,
    pub(super) models: usize,
    pub(super) last_ms: i64,
    pub(super) tokens: Tokens,
    pub(super) cost: f64,
    pub(super) unpriced: u64,
    pub(super) calls: Option<u64>,
    pub(super) timed: Counters,
}

impl SessionUse {
    /// Output tokens in a second, of the usage that has a duration.
    pub(super) fn rate(&self) -> Option<u64> {
        let duration = self.timed.total_duration_ms;
        let output = self.timed.timed_output_tokens.checked_mul(1_000)?;
        let rate = (output + duration / 2).checked_div(duration)?;
        u64::try_from(rate).ok().filter(|&rate| rate > 0)
    }
}

/// A session with what only a Hub needs.
struct Session {
    id: String,
    started_ms: Option<i64>,
    parent: Option<String>,
    models: BTreeMap<String, u64>,
    shown: SessionUse,
}

#[derive(Deserialize)]
struct SessionReport {
    entries: Rows<ScannerRow>,
    #[serde(default)]
    sessions: Rows<SessionTime>,
}

/// The latest first.
fn sessions(report: SessionReport) -> impl Iterator<Item = Session> {
    let mut rows: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for row in report.entries {
        if let Some(id) = row.session_id.clone() {
            let key = (row.client, id);
            rows.entry(key).or_default().push(row);
        }
    }
    let mut times: Vec<_> = report
        .sessions
        .into_iter()
        .filter_map(|time| {
            let last = time.last_active_ms.filter(|&ms| ms > 0)?;
            let started = time.first_active_ms.filter(|&ms| ms > 0);
            let parent = time.parent_session_id;
            let parent = parent.filter(|id| !id.is_empty() && *id != time.session_id);
            Some((last, (time.client, time.session_id), started, parent))
        })
        .collect();
    times.sort_unstable_by(|a, b| b.cmp(a));
    times
        .into_iter()
        .filter_map(move |(last_ms, key, started_ms, parent)| {
            let rows = rows.remove(&key)?;
            let mut session = SessionUse {
                tool: key.0.tool,
                model: String::new(),
                models: 0,
                last_ms,
                tokens: Tokens::default(),
                cost: 0.0,
                unpriced: 0,
                calls: Some(0),
                timed: Counters::default(),
            };
            let mut models: BTreeMap<_, u64> = BTreeMap::new();
            for row in rows {
                let tokens = row.tokens().ok()?;
                session.tokens.add(tokens).ok()?;
                // The scanner writes a missing price as zero.
                match row.cost.filter(|&cost| cost > 0.0) {
                    Some(cost) => session.cost += cost,
                    None => session.unpriced += tokens.total(),
                }
                session.calls = session
                    .calls
                    .zip(row.message_count)
                    .and_then(|(sum, count)| sum.checked_add(count));
                session.timed.add(row.timed(tokens).unwrap_or_default());
                let model = key.0.tool.shared_model(&row.model).into_owned();
                *models.entry(model).or_default() += tokens.total();
            }
            session.models = models.len();
            session.model = models.iter().max_by_key(|(_, tokens)| **tokens)?.0.clone();
            (session.tokens.total() > 0).then_some(Session {
                id: key.1,
                started_ms,
                parent,
                models,
                shown: session,
            })
        })
}

fn first_of_month(day: NaiveDate) -> NaiveDate {
    day.with_day(1).expect("every month has a first day")
}

#[cfg(desktop)]
pub(super) struct Watch {
    _watcher: notify::RecommendedWatcher,
    pub(super) changed: std::sync::Arc<tokio::sync::Notify>,
}

pub(crate) struct Scanner<'a> {
    executable: &'a Path,
    clients: Vec<ScannerClient>,
    client_argument: String,
    environment: Vec<(&'static str, OsString)>,
    cache: PathBuf,
    whole: WholeReports,
    left_out: LeftOut,
    #[cfg(windows)]
    wsl: Option<std::sync::Arc<crate::usage::AgentWsl>>,
    #[cfg(windows)]
    archive: Option<std::sync::Arc<crate::usage::AgentArchive>>,
    #[cfg(windows)]
    wsl_input: RefCell<Option<crate::usage::AgentWslInput>>,
    /// What [`Scanner::newly_left_out`] said last.
    told: RefCell<Option<String>>,
}

impl<'a> Scanner<'a> {
    pub(crate) fn new(
        executable: &'a Path,
        clients: Vec<ScannerClient>,
        cache: PathBuf,
    ) -> io::Result<Self> {
        let client_argument = clients
            .iter()
            .map(|client| client.id)
            .collect::<Vec<_>>()
            .join(",");
        let environment = ENVIRONMENT
            .iter()
            .filter_map(|&key| std::env::var_os(key).map(|value| (key, value)))
            .collect();
        if client_argument.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select at least one collection client.",
            ));
        }
        if clients.iter().any(|client| client.tool == Tool::Cursor)
            && !cache.join("cursor-cache").is_dir()
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Place the Cursor cache in the agent state directory under tokscale/cursor-cache.",
            ));
        }
        Ok(Self {
            executable,
            clients,
            client_argument,
            environment,
            cache,
            whole: WholeReports::default(),
            left_out: LeftOut::default(),
            #[cfg(windows)]
            wsl: None,
            #[cfg(windows)]
            archive: None,
            #[cfg(windows)]
            wsl_input: RefCell::new(None),
            told: RefCell::default(),
        })
    }

    /// The names of the tools with records that could not be read.
    pub(super) fn left_out(&self) -> Option<String> {
        let tools = self.left_out.tools();
        let names = tools.iter().map(|tool| tool.map_or("Tokscale", Tool::name));
        let names = names.collect::<Vec<_>>().join(", ");
        (!names.is_empty()).then_some(names)
    }

    /// The same names only once, until they change.
    pub(super) fn newly_left_out(&self) -> Option<String> {
        let now = self.left_out();
        let before = self.told.replace(now.clone());
        now.filter(|now| before.as_ref() != Some(now))
    }

    /// What the scanner calls itself.
    pub(super) async fn version(&self) -> Option<String> {
        let mut command = self.program();
        command.arg("--version");
        let run = tokio::time::timeout(SCAN_TIMEOUT, command.output()).await;
        let output = run.ok()?.ok().filter(|output| output.status.success())?;
        let text = String::from_utf8(output.stdout).ok()?;
        let line = text.lines().next()?.trim();
        (!line.is_empty()).then(|| line.chars().take(80).collect())
    }

    /// Reads the usage of Today, This Month and All Time, and whether prices were available.
    pub(crate) async fn reports(&self) -> io::Result<([ModelReport; 3], bool)> {
        let (reports, graph, partial, _) = self.usage().await?;
        Ok((
            reports,
            !partial && graph.is_some_and(|graph| !graph.partial()),
        ))
    }

    #[cfg(windows)]
    pub(super) fn with_sources(mut self, wsl: bool, archive: bool) -> io::Result<Self> {
        self.wsl = (wsl && !archive).then(Default::default);
        if archive {
            let from = |key: &str| {
                self.environment
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| PathBuf::from(value))
                    .filter(|path| path.is_absolute())
            };
            let home = from("HOME")
                .or_else(|| from("USERPROFILE"))
                .or_else(crate::platform::user_home)
                .ok_or_else(|| io::Error::other("Could not locate the agent's home directory."))?;
            self.archive = Some(std::sync::Arc::new(crate::usage::AgentArchive::open(
                self.executable.to_path_buf(),
                self.cache.clone(),
                home,
                wsl,
                self.clients.clone(),
                self.environment.clone(),
            )));
        }
        Ok(self)
    }

    fn allows_report_client(&self, client: ScannerClient) -> bool {
        #[cfg(windows)]
        if self.archive.is_some() && client.id == client.tool.id() {
            return self
                .clients
                .iter()
                .any(|selected| selected.tool == client.tool);
        }
        self.clients.contains(&client)
    }

    /// The usage with its days, the latest sessions if someone wants to see them, and those of
    /// this month for a Hub that knows this computer as `share`.
    pub(super) async fn overview(&self, latest: bool, share: Option<&str>) -> io::Result<Overview> {
        #[cfg(windows)]
        if let Some(archive) = self.archive.clone() {
            tokio::task::spawn_blocking(move || archive.refresh())
                .await
                .map_err(io::Error::other)?
                .map_err(io::Error::other)?;
        }
        #[cfg(windows)]
        if let Some(wsl) = self.wsl.clone() {
            let cache = self.cache.clone();
            let clients = self.clients.clone();
            let inputs = tokio::task::spawn_blocking(move || wsl.inputs(&cache, &clients))
                .await
                .map_err(io::Error::other)?;
            self.wsl_input.replace(Some(inputs));
        }
        let (reports, graph, partial, graph_matched) = self.usage().await?;
        let (sessions, shared) = if latest || share.is_some() {
            self.sessions(share).await.unzip()
        } else {
            (None, None)
        };
        // At midnight they can be of another day than the totals.
        let same_day = reports[0].day == Local::now().date_naive();
        let shared = shared.filter(|_| share.is_some() && same_day);
        Ok(Overview {
            partial,
            reports,
            graph,
            graph_matched,
            sessions,
            shared,
        })
    }

    async fn usage(&self) -> io::Result<([ModelReport; 3], Option<Graph>, bool, bool)> {
        let day = Local::now().date_naive();
        let first = first_of_month(day);
        let zone = local_zone().unwrap_or_else(|| "UTC".to_owned());
        let command = self.windows(&zone, day, "client,model");
        let WindowBatch {
            schema_version,
            mut windows,
            ..
        } = read::<WindowBatch<ScannerModelReport>>(command, self).await?;
        if schema_version != 1 || windows.len() != 3 {
            return Err(io::Error::other(
                "Tokscale returned incomplete usage ranges.",
            ));
        }
        let partial = windows.values().any(|report| {
            #[cfg(windows)]
            if report.retained_partial {
                return true;
            }
            !report.entries.left_out().is_empty()
        });
        let graph = self.read_graph(&zone).await.filter(|graph| {
            graph
                .contributions
                .iter()
                .flat_map(|row| &row.clients)
                .all(|row| self.allows_report_client(row.client))
        });
        let dates = graph.iter().flat_map(|graph| &graph.contributions);
        let mut report_for = |key, range: Option<std::ops::RangeInclusive<_>>| {
            let report = windows
                .remove(key)
                .ok_or_else(|| io::Error::other("Tokscale omitted a usage range."))?;
            if report
                .entries
                .iter()
                .any(|row| !self.allows_report_client(row.client))
            {
                return Err(io::Error::other(
                    "Tokscale returned a client outside the selected collection scope.",
                ));
            }
            let (models, matched) = read_model_report_with_coverage(
                report,
                dates
                    .clone()
                    .filter(|row| range.as_ref().is_none_or(|range| range.contains(&row.date))),
                day,
            )
            .map_err(io::Error::other)?;
            if models.day != Local::now().date_naive() {
                return Err(io::Error::other(
                    "The local date changed during collection.",
                ));
            }
            Ok((models, matched))
        };
        let (today, _) = report_for("today", Some(day..=day))?;
        let (month, _) = report_for("month", Some(first..=day))?;
        let (all, matched) = report_for("allTime", None)?;
        Ok((
            [today, month, all],
            graph.filter(|_| !partial),
            partial,
            matched == GraphCoverage::Matched,
        ))
    }

    fn windows(&self, zone: &str, day: NaiveDate, group_by: &str) -> Command {
        let first = first_of_month(day);
        let mut command = self.command(zone);
        command
            .args(["--json", "--group-by", group_by])
            .arg("--window")
            .arg(format!("today:{day}:{day}"))
            .arg("--window")
            .arg(format!("month:{first}:{day}"))
            .args(["--window", "allTime::"]);
        command
    }

    /// The latest sessions of each period, and all of today and this month for a Hub. Without
    /// them the rest is still worth showing.
    async fn sessions(
        &self,
        device: Option<&str>,
    ) -> Option<([Vec<SessionUse>; 3], [Vec<(String, Value)>; 2])> {
        let zone = local_zone().unwrap_or_else(|| "UTC".to_owned());
        let day = Local::now().date_naive();
        let command = self.windows(&zone, day, "client,session,model");
        let mut batch = read::<WindowBatch<SessionReport>>(command, self)
            .await
            .ok()?;
        let mut period = |key, device: Option<&str>| {
            let report = batch.windows.remove(key)?;
            if report
                .entries
                .iter()
                .any(|row| !self.allows_report_client(row.client))
                || report
                    .sessions
                    .iter()
                    .any(|row| !self.allows_report_client(row.client))
            {
                return None;
            }
            let mut latest = Vec::new();
            let mut shared = Vec::new();
            for session in sessions(report) {
                if latest.len() < LATEST {
                    latest.push(session.shown.clone());
                } else if device.is_none() {
                    break;
                }
                shared.extend(device.map(|device| shared_sessions::row(device, session)));
            }
            Some((latest, shared))
        };
        let (today, shared_today) = period("today", device)?;
        let (month, shared_month) = period("month", device)?;
        let (all, _) = period("allTime", None)?;
        Some(([today, month, all], [shared_today, shared_month]))
    }

    pub(super) async fn projects(
        &self,
        totals: &[ModelReport; 3],
    ) -> Option<[crate::hub::projects::ProjectReport; 3]> {
        let day = Local::now().date_naive();
        if day != totals[0].day {
            return None;
        }
        let zone = local_zone().unwrap_or_else(|| "UTC".to_owned());
        let command = self.windows(&zone, day, "client,workspace,session,model");
        let batch: WindowBatch<projects::Report> = read(command, self).await.ok()?;
        if batch.schema_version != 1 {
            return None;
        }
        let mut windows = batch.windows;
        let mut period = |key, index| {
            windows
                .remove(key)?
                .projects(|client| self.allows_report_client(client), &totals[index])
        };
        Some([
            period("today", 0)?,
            period("month", 1)?,
            period("allTime", 2)?,
        ])
    }

    /// The update for a Hub.
    pub(super) fn update(
        &self,
        reports: &[ModelReport; 3],
        history: Option<(&Graph, bool, bool)>,
        device: &str,
        name: &str,
        interval: Duration,
    ) -> io::Result<Value> {
        let day = reports[0].day;
        let mut periods = Map::new();
        for (key, models) in ["today", "month", "allTime"].into_iter().zip(reports) {
            let period = model_period(models)
                .filter(|period| {
                    period["totalTokens"]
                        .as_u64()
                        .is_some_and(|n| n <= MAX_SAFE_TOKENS)
                })
                .ok_or_else(|| {
                    io::Error::other("Tokscale returned usage beyond the supported range.")
                })?;
            periods.insert(key.to_owned(), period);
        }
        let (system, version) = os();
        let mut report = json!({
            "deviceId":device,
            "hostname":name,
            "deviceKind":crate::device_kind::host().id(),
            "platform":platform(),
            "osName":system,
            "osVersion":version,
            "agentVersion":env!("CARGO_PKG_VERSION"),
            "agentRuntime":"headless-agent",
            "syncUploadIntervalMs":match interval.as_secs() {
                0..=300 => 0,
                301..=600 => 600_000,
                601..=1200 => 1_200_000,
                _ => 1_800_000,
            },
            "updatedAt":Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            "projectsEnabled":false,
            "periods":periods,
            "periodWindows":period_windows(day),
        });
        // A Hub keeps the last history when an update has none.
        let history = history.and_then(|(graph, share_lifetime, matched)| {
            if share_lifetime {
                matched
                    .then(|| scanned_history(graph, &reports[0], &reports[2]))
                    .flatten()
            } else {
                rolling_history(graph, &reports[0])
            }
        });
        if let Some(history) = history {
            report["history"] = history;
            report["historyAvailable"] = true.into();
        }
        name_tracked(&mut report, |tool| {
            self.clients.iter().any(|client| client.tool == tool)
        });
        Ok(report)
    }

    fn command(&self, zone: &str) -> Command {
        let mut command = self.program();
        Self::common(&mut command, zone, &self.client_argument);
        command
    }

    async fn read_graph(&self, zone: &str) -> Option<Graph> {
        let mut graph = self.program();
        graph.arg("graph");
        Self::common(&mut graph, zone, &self.client_argument);
        read(graph, self).await.ok()
    }

    #[cfg(desktop)]
    pub(super) fn watch(&self) -> Option<Watch> {
        use notify::{Event, RecursiveMode, Watcher};
        let home = crate::platform::user_home()?;
        let chosen = |key, fallback: &str| {
            self.environment
                .iter()
                .find(|(stored, value)| *stored == key && !value.is_empty())
                .map_or_else(|| home.join(fallback), |(_, value)| PathBuf::from(value))
        };
        let paths = [
            (Tool::Codex, chosen("CODEX_HOME", ".codex").join("sessions")),
            (
                Tool::Codex,
                chosen("CODEX_HOME", ".codex").join("archived_sessions"),
            ),
            (
                Tool::Claude,
                chosen("CLAUDE_CONFIG_DIR", ".claude").join("projects"),
            ),
        ];
        let changed = std::sync::Arc::new(tokio::sync::Notify::new());
        let notify = changed.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let Ok(event) = event else { return };
            if !event.kind.is_access()
                && event.paths.iter().any(|path| {
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
                })
            {
                notify.notify_one();
            }
        })
        .ok()?;
        let mut any = false;
        for (tool, path) in paths {
            if self.clients.iter().any(|client| client.tool == tool)
                && fs::symlink_metadata(&path).is_ok_and(|info| info.is_dir())
                && watcher.watch(&path, RecursiveMode::Recursive).is_ok()
            {
                any = true;
            }
        }
        any.then_some(Watch {
            _watcher: watcher,
            changed,
        })
    }

    fn program(&self) -> Command {
        let mut command = Command::new(self.executable);
        command
            .env_clear()
            .envs(
                self.environment
                    .iter()
                    .map(|(key, value)| (OsStr::new(key), value)),
            )
            .env("TOKSCALE_CONFIG_DIR", &self.cache)
            .env("TOKSCALE_PRICING_CACHE_ONLY", "1")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        if let Some(input) = self.wsl_input.borrow().as_ref() {
            command.env("TOKSCALE_EXTRA_DIRS", &input.folders);
        }
        command
    }

    fn common(command: &mut Command, zone: &str, clients: &str) {
        command.args([
            "--offline",
            "--bucket-timezone",
            zone,
            "--no-spinner",
            "--client",
            clients,
        ]);
    }
}

async fn read<T: DeserializeOwned>(command: Command, scanner: &Scanner<'_>) -> io::Result<T> {
    let arguments: Vec<_> = command.as_std().get_args().map(OsStr::to_owned).collect();
    #[cfg(not(windows))]
    let (bytes, ended) = read_child(command).await?;
    #[cfg(windows)]
    let (bytes, ended) = if let Some(archive) = scanner.archive.clone() {
        let read = arguments.clone();
        let bytes = tokio::task::spawn_blocking(move || archive.read(read))
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_REPORT_BYTES {
            return Err(io::Error::other("Tokscale returned an oversized report."));
        }
        (bytes, true)
    } else {
        let (bytes, ended) = read_child(command).await?;
        (
            merge_wsl_copies(scanner, &arguments, bytes, ended).await?,
            ended,
        )
    };
    if !scanner
        .whole
        .accept_scan(arguments, Outline::read(&bytes), ended, &scanner.left_out)
    {
        return Err(io::Error::other(
            "Tokscale could not finish collecting usage.",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other("Tokscale returned an invalid report."))
}

#[cfg(windows)]
async fn merge_wsl_copies(
    scanner: &Scanner<'_>,
    arguments: &[OsString],
    bytes: Vec<u8>,
    ended: bool,
) -> io::Result<Vec<u8>> {
    let copies = scanner
        .wsl_input
        .borrow()
        .as_ref()
        .map(|input| input.copies.clone())
        .unwrap_or_default();
    if copies.is_empty() {
        return Ok(bytes);
    }
    let unreadable =
        || io::Error::other("Tokscale could not finish reading Windows and staged WSL usage.");
    if !ended || Outline::read(&bytes).error {
        return Err(unreadable());
    }
    let mut report: Value = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    for (path, clients) in copies {
        let mut command = scanner.program();
        command.env_remove("TOKSCALE_EXTRA_DIRS");
        let mut args = arguments.iter();
        while let Some(arg) = args.next() {
            if arg == "--client" {
                let _ = args.next();
            } else {
                command.arg(arg);
            }
        }
        command.args(["--client", &clients, "--home"]).arg(path);
        let (found, ended) = read_child(command).await?;
        if !ended || Outline::read(&found).error {
            return Err(unreadable());
        }
        let copied = serde_json::from_slice(&found).map_err(|_| unreadable())?;
        if !crate::usage::AgentWslInput::same_report(&report, &copied) {
            return Err(unreadable());
        }
        crate::usage::AgentWslInput::merge(&mut report, copied);
    }
    let bytes = serde_json::to_vec(&report)?;
    if bytes.len() as u64 > MAX_REPORT_BYTES {
        return Err(io::Error::other("Tokscale returned an oversized report."));
    }
    Ok(bytes)
}

async fn read_child(mut command: Command) -> io::Result<(Vec<u8>, bool)> {
    let mut child = command
        .spawn()
        .map_err(|_| io::Error::other("Could not start Tokscale."))?;
    // Dropping the job also ends anything a scanner wrapper started.
    #[cfg(windows)]
    let _job = child
        .raw_handle()
        .and_then(crate::windows::child_job::ChildJob::attach);
    let mut stdout = child
        .stdout
        .take()
        .expect("Tokscale stdout is piped")
        .take(MAX_REPORT_BYTES + 1);
    let report = tokio::time::timeout(SCAN_TIMEOUT, async {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).await?;
        if bytes.len() as u64 > MAX_REPORT_BYTES {
            return Err(io::Error::other("Tokscale returned an oversized report."));
        }
        let ended = child.wait().await?.success();
        Ok((bytes, ended))
    })
    .await;
    match report {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(error)) => {
            let _ = child.kill().await;
            Err(error)
        }
        Err(_) => {
            let _ = child.kill().await;
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Tokscale collection timed out.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner_report::ModelUsage;

    #[cfg(windows)]
    #[test]
    fn staged_windows_and_wsl_reports_must_have_the_same_windows_and_groups() {
        let today = json!({"groupBy":"client,model","entries":[]});
        let batch = json!({"schemaVersion":1,"windows":{"today":today}});
        assert!(crate::usage::AgentWslInput::same_report(&today, &today));
        assert!(crate::usage::AgentWslInput::same_report(&batch, &batch));
        assert!(!crate::usage::AgentWslInput::same_report(
            &today,
            &json!({"error":"incomplete"})
        ));
        assert!(!crate::usage::AgentWslInput::same_report(
            &batch,
            &json!({"schemaVersion":1,"windows":{}})
        ));
        assert!(!crate::usage::AgentWslInput::same_report(
            &today,
            &json!({"groupBy":"client,session,model","entries":[]})
        ));
    }

    #[test]
    fn a_tool_that_is_missing_after_midnight_is_noticed() {
        let whole = WholeReports::default();
        let scan = |ranges: [String; 2], tools: &[&'static str], ended| {
            let outline = Outline {
                tools: Some(tools.iter().copied().collect()),
                ..Outline::default()
            };
            whole.accept(ranges.map(OsString::from).into(), outline, ended)
        };
        let usage = |day: &str| [format!("today:{day}:{day}"), "allTime::".to_owned()];
        assert!(scan(usage("2026-12-01"), &["claude", "codex"], true));
        assert!(!scan(usage("2026-12-02"), &["codex"], false));
        assert!(scan(usage("2026-12-02"), &["claude", "codex"], false));
        // A new day can have fewer tools than the last one.
        let today = |day: &str| ["--since".to_owned(), day.to_owned()];
        assert!(scan(today("2026-12-01"), &["claude", "codex"], true));
        assert!(!scan(today("2026-12-01"), &["codex"], false));
        assert!(scan(today("2026-12-02"), &["codex"], false));
    }

    #[test]
    fn the_latest_sessions_keep_their_figures_and_nothing_private() {
        let row = |client: &str, id: Option<&str>, model: &str, input: u64, cost: f64| {
            json!({
                "client": client, "sessionId": id, "model": model, "input": input, "output": 40,
                "cacheRead": 50, "cacheWrite": 0, "reasoning": 0, "messageCount": 2, "cost": cost,
                "title": "generated title", "performance": {
                    "timedTokens": 90, "timedOutputTokens": 40, "timedReasoningTokens": 0,
                    "totalDurationMs": 400
                }
            })
        };
        let time = |client: &str, id: &str, last: i64| json!({"client": client, "sessionId": id, "lastActiveMs": last});
        let report = json!({
            "groupBy": "client,session,model",
            "entries": [
                row("codex", Some("old"), "gpt-5.4", 10, 0.5),
                row("codex", Some("new"), "gpt-5.4", 10, 0.5),
                row("codex", Some("new"), "gpt-5.5", 100, 0.0),
                row("claude", Some("new"), "claude-sonnet-4-6", 10, 0.5),
                row("claude", Some("third"), "claude-sonnet-4-6", 10, 0.5),
                row("claude", None, "claude-sonnet-4-6", 10, 0.5),
                row("claude", Some("no time"), "claude-sonnet-4-6", 10, 0.5),
            ],
            "sessions": [
                time("codex", "old", 5), time("claude", "new", 20), time("codex", "new", 30),
                time("claude", "third", 10), time("claude", "gone", 40), time("claude", "no time", 0),
            ],
        });
        let sessions: Vec<_> = sessions(serde_json::from_value(report).unwrap()).collect();
        let last: Vec<_> = sessions.iter().map(|row| row.shown.last_ms).collect();
        assert_eq!(last, [30, 20, 10, 5]);
        let first = &sessions[0].shown;
        assert_eq!((first.model.as_str(), first.models), ("gpt-5.5", 2));
        assert_eq!((first.tokens.total(), first.calls), (290, Some(4)));
        assert_eq!((first.cost, first.unpriced), (0.5, 190));
        assert_eq!(first.rate(), Some(100));
    }

    #[test]
    fn a_hub_gets_sessions_under_the_identifier_of_the_app_without_their_names() {
        let report = json!({
            "entries": [{
                "client": "codex", "sessionId": "private-id", "model": "gpt-5.4", "input": 10,
                "output": 40, "cacheRead": 50, "cacheWrite": 0, "reasoning": 5,
                "messageCount": 2, "cost": 0.5,
            }],
            "sessions": [{
                "client": "codex", "sessionId": "private-id", "title": "private title",
                "firstActiveMs": 1_700_000_000_000_i64, "lastActiveMs": 1_700_000_060_000_i64,
                "parentSessionId": "private-parent",
            }],
        });
        let sessions = sessions(serde_json::from_value(report).unwrap());
        let rows: Vec<_> = sessions
            .map(|row| shared_sessions::row("pc", row))
            .collect();
        let identity = crate::hub::fixed_ranges::session_identity("private-id");
        let id = crate::hub::fixed_ranges::shared_session_id("pc", Tool::Codex, &identity);
        let mut update = json!({"periods": {"today": {}, "month": {}}});
        shared_sessions::add(&mut update, [rows.clone(), rows]);
        assert!(!update.to_string().contains("private"), "{update}");
        let row = &update["periods"]["month"]["sessions"][format!("codex:{id}")];
        assert_eq!(row["sessionId"], id);
        assert_eq!(row["totalTokens"], 105);
        assert_eq!(row["outputTokens"], 45);
        assert_eq!(row["costUsd"], 0.5);
        assert_eq!(row["models"], json!({"gpt-5.4": 105}));
        assert_eq!(row["startedAt"], "2023-11-14T22:13:20.000Z");
        assert_eq!(row["lastUsedAt"], "2023-11-14T22:14:20.000Z");
        assert_eq!(row["parentClient"], "codex");
    }

    /// Each question of the terminal, about the usage, its days and the sessions, remembers its
    /// own last whole report.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_report_with_an_error_or_without_a_tool_never_counts() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("scanner.cmd");
        let cache = root.path().join("cache");
        let answers = |tools: &[&str], error: Option<&str>, code: u8| {
            let rows: Vec<_> = tools
                .iter()
                .map(|tool| {
                    json!({
                        "client": tool, "sessionId": "generated", "model": "gpt-5.4", "input": 10,
                        "output": 1, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0,
                        "messageCount": 1, "cost": 0.5,
                    })
                })
                .collect();
            let times: Vec<_> = tools
                .iter()
                .map(|tool| json!({"client": tool, "sessionId": "generated", "lastActiveMs": 5}))
                .collect();
            for (name, group) in [
                ("usage", "client,model"),
                ("sessions", "client,session,model"),
            ] {
                let report = json!({"groupBy": group, "entries": rows, "sessions": times});
                let windows = json!({"today": report, "month": report, "allTime": report});
                let mut batch = json!({"schemaVersion": 1, "windows": windows});
                if let Some(error) = error {
                    batch["error"] = json!(error);
                }
                let file = root.path().join(format!("{name}.json"));
                fs::write(file, batch.to_string()).unwrap();
            }
            let script = format!(
                "@if \"%1\"==\"graph\" exit /b 1\r\n\
                 @echo %* | %SystemRoot%\\System32\\findstr.exe /c:\"session\" >nul\r\n\
                 @if errorlevel 1 (type \"%~dp0usage.json\") else (type \"%~dp0sessions.json\")\r\n\
                 @exit /b {code}\r\n"
            );
            fs::write(&program, script).unwrap();
        };
        let client = |id: &str| serde_json::from_value(json!(id)).unwrap();
        let clients = vec![client("codex"), client("claude")];
        let scanner = Scanner::new(&program, clients, cache).unwrap();
        // The tools with usage today, and how many sessions there are.
        let read = async || {
            let overview = scanner.overview(true, None).await.ok()?;
            let sessions = overview.sessions.map(|[today, ..]| today.len());
            Some((overview.reports[0].tools.len(), sessions))
        };
        answers(&["codex", "claude"], Some("No access"), 0);
        assert_eq!(read().await, None);
        answers(&["codex", "claude"], None, 0);
        assert_eq!(read().await, Some((2, Some(2))));
        answers(&["codex"], None, 3);
        assert_eq!(read().await, None);
        assert!(scanner.sessions(None).await.is_none());
        answers(&["codex", "claude"], None, 3);
        assert_eq!(read().await, Some((2, Some(2))));
        // The scanner finished, so the usage is really gone.
        answers(&["codex"], None, 0);
        assert_eq!(read().await, Some((1, Some(1))));
        // A row of an unknown tool only costs itself, and is named once.
        assert_eq!(scanner.left_out(), None);
        answers(&["codex", "generated"], None, 0);
        for told in [Some("Tokscale".to_owned()), None] {
            assert_eq!(read().await, Some((1, Some(1))));
            assert_eq!(scanner.newly_left_out(), told);
        }
        assert_eq!(scanner.left_out().as_deref(), Some("Tokscale"));
        assert!(scanner.overview(false, None).await.unwrap().partial);
        answers(&["codex"], None, 0);
        assert_eq!(read().await, Some((1, Some(1))));
        assert_eq!(scanner.left_out(), None);
    }

    #[test]
    fn the_history_has_every_day_and_ends_with_the_period_of_today() {
        let row = |client: &str, input: u64, kind: &str| {
            json!({
                "client": client, "modelId": "generated", "cost": 0.5, "messages": 1,
                "tokens": {"input": input, "output": 1, "cacheRead": 2, "cacheWrite": 3, "reasoning": 4},
                "costProvenance": {"kind": kind},
            })
        };
        let day = Local::now().date_naive();
        let ago = |days| day - chrono::Days::new(days);
        let graph: Graph = serde_json::from_value(json!({"contributions": [
            {"date": ago(400), "clients": [row("codex", 1_000, "estimated")]},
            {"date": ago(60), "clients": [row("codex", 90, "estimated"), row("claude", 40, "unavailable")]},
            {"date": ago(2), "clients": [row("codex", 90, "estimated")]},
            // More was used between the two questions to the scanner.
            {"date": day, "clients": [row("codex", 990, "estimated")]},
        ]}))
        .unwrap();
        let tokens = Tokens {
            input: 7,
            ..Tokens::default()
        };
        let usage = ModelUsage {
            tokens,
            cost_usd: 0.25,
            unpriced_tokens: 0,
        };
        let report = ModelReport {
            unsorted: Default::default(),
            day,
            models: BTreeMap::new(),
            tools: BTreeMap::from([(Tool::Codex, usage)]),
            timing: None,
        };
        let client = serde_json::from_value(json!("codex")).unwrap();
        let scanner = Scanner::new(Path::new("scanner"), vec![client], PathBuf::new()).unwrap();
        let update = |graph: Option<&Graph>| {
            let mut all = report.clone();
            if let Some(graph) = graph {
                all.tools.clear();
                for row in graph.contributions.iter().flat_map(|row| &row.clients) {
                    all.tools
                        .entry(row.client.tool)
                        .or_default()
                        .add(row.usage().unwrap())
                        .unwrap();
                }
            }
            let reports = [report.clone(), report.clone(), all];
            scanner
                .update(
                    &reports,
                    graph.map(|graph| (graph, true, true)),
                    "generated",
                    "Generated",
                    Duration::ZERO,
                )
                .unwrap()
        };
        let body = update(Some(&graph));
        assert_eq!(body["historyAvailable"], true);
        let (system, version) = os();
        assert_eq!(body["platform"], platform());
        assert_eq!(
            (&body["osName"], &body["osVersion"]),
            (&json!(system), &json!(version))
        );
        let daily = body["history"]["daily"].as_array().unwrap();
        // The days of the activity calendar, with or without usage.
        assert_eq!(daily.len(), 370);
        let on = |days| {
            daily
                .iter()
                .find(|row| row["date"] == json!(ago(days)))
                .unwrap()
        };
        assert_eq!(on(0)["tokens"], body["periods"]["today"]["totalTokens"]);
        assert_eq!(
            (&on(0)["tokens"], &on(0)["cost"]),
            (&json!(7), &json!(0.25))
        );
        assert_eq!(on(1)["tokens"], 0);
        assert_eq!(
            (&on(2)["tokens"], &on(2)["outputTokens"]),
            (&json!(100), &json!(5))
        );
        let old = on(60);
        assert_eq!(
            (&old["tokens"], &old["unpricedTokens"]),
            (&json!(146), &json!(46))
        );
        assert_eq!(
            (&old["cost"], &old["perClient"]["codex"]["cost"]),
            (&json!(0.5), &json!(0.5))
        );
        assert_eq!(
            old["perClient"]["claude"],
            json!({"tokens": 46, "unpricedTokens": 46, "messages": 1})
        );
        assert_eq!(old["unclassifiedTokens"], 146);
        let history = &body["history"];
        let old_month = ago(400).format("%Y-%m").to_string();
        let older = history["monthly"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["month"] == old_month)
            .unwrap();
        assert_eq!(older["tokens"], 1_010);
        assert_eq!(older["cost"], 0.5);
        // Today's separately verified tokens were different, so its old timing isn't attached.
        assert_eq!(history["summary"]["activeDaysComplete"], false);
        assert!(on(0).get("messages").is_none());
        assert!(!body.to_string().contains("private"));
        // The first month is whole, or its total would be missing.
        let used = json!({"date": ago(40), "clients": [row("codex", 9, "estimated")]});
        let short = serde_json::from_value(json!({"contributions": [used]})).unwrap();
        let body = update(Some(&short));
        let month = first_of_month(ago(40));
        assert_eq!(body["history"]["daily"][0]["date"], json!(month));
        let months = body["history"]["monthly"].as_array().unwrap();
        assert_eq!(months[0]["month"], month.format("%Y-%m").to_string());
        assert_eq!(
            (&months[0]["tokens"], months.len() >= 2),
            (&json!(19), true)
        );
        // Without the days of the scanner, the Hub keeps the history that it has.
        assert!(update(None).get("history").is_none());
    }

    #[test]
    fn a_dry_run_can_stage_live_and_archived_cursor_exports() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let cache = source.path().join("cursor-cache");
        fs::create_dir_all(cache.join("archive")).unwrap();
        fs::write(cache.join("usage.json"), b"generated usage").unwrap();
        fs::write(cache.join("archive/usage.saved.json"), b"generated history").unwrap();
        fs::write(cache.join("session.json"), b"unrelated data").unwrap();
        stage_cursor_cache(source.path(), target.path()).unwrap();
        let copy = target.path().join("cursor-cache");
        assert_eq!(
            fs::read(copy.join("usage.json")).unwrap(),
            b"generated usage"
        );
        assert_eq!(
            fs::read(copy.join("archive/usage.saved.json")).unwrap(),
            b"generated history"
        );
        assert!(!copy.join("session.json").exists());
        assert_eq!(
            fs::read(cache.join("usage.json")).unwrap(),
            b"generated usage"
        );
    }
}
