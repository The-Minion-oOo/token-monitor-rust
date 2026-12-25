use crate::hub_wire::{local_zone, model_period, name_tracked, period_windows};
use crate::scanner_report::{
    Graph, ModelReport, ScannerClient, ScannerModelReport, Tool, WindowBatch, is_complete_report,
    read_model_report,
};
use chrono::{Datelike, Local, SecondsFormat, Utc};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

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

pub(crate) struct Scanner<'a> {
    executable: &'a Path,
    clients: Vec<ScannerClient>,
    client_argument: String,
    environment: Vec<(&'static str, OsString)>,
    cache: PathBuf,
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
        })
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
        let day = Local::now().date_naive();
        let first = day.with_day(1).expect("every month has a first day");
        let zone = local_zone().unwrap_or_else(|| "UTC".to_owned());
        let mut command = self.command(&zone);
        command
            .args(["--json", "--group-by", "client,model"])
            .arg("--window")
            .arg(format!("today:{day}:{day}"))
            .arg("--window")
            .arg(format!("month:{first}:{day}"))
            .args(["--window", "allTime::"]);
        let WindowBatch {
            schema_version,
            mut windows,
        } = read::<WindowBatch<ScannerModelReport>>(command).await?;
        if schema_version != 1 || windows.len() != 3 {
            return Err(io::Error::other(
                "Tokscale returned incomplete usage ranges.",
            ));
        }
        let graph = self.read_graph(&zone).await;
        let dates = graph.iter().flat_map(|graph| &graph.contributions);
        let mut report_for = |key, range: Option<std::ops::RangeInclusive<_>>| {
            let report = windows
                .remove(key)
                .ok_or_else(|| io::Error::other("Tokscale omitted a usage range."))?;
            if report
                .entries
                .iter()
                .any(|row| !self.clients.contains(&row.client))
            {
                return Err(io::Error::other(
                    "Tokscale returned a client outside the selected collection scope.",
                ));
            }
            let models = read_model_report(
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
            Ok(models)
        };
        let reports = [
            report_for("today", Some(day..=day))?,
            report_for("month", Some(first..=day))?,
            report_for("allTime", None)?,
        ];
        Ok((reports, graph.is_some()))
    }

    pub(super) async fn collect(
        &self,
        device: &str,
        name: &str,
        interval: Duration,
    ) -> io::Result<Value> {
        let (reports, _) = self.reports().await?;
        let day = reports[0].day;
        let mut periods = Map::new();
        for (key, models) in ["today", "month", "allTime"].into_iter().zip(reports) {
            let period = model_period(&models)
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
        let mut report = json!({
            "deviceId":device,
            "hostname":name,
            "deviceKind":"agent",
            "platform": match std::env::consts::OS {
                "windows" => "win32",
                "macos" => "darwin",
                platform => platform,
            },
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
        read(graph).await.ok()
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

async fn read<T: DeserializeOwned>(mut command: Command) -> io::Result<T> {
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
        if !child.wait().await?.success() && !is_complete_report(&bytes) {
            return Err(io::Error::other(
                "Tokscale could not finish collecting usage.",
            ));
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::other("Tokscale returned an invalid report."))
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
