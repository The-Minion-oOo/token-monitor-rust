//! Scanner reports for single WSL homes, kept until something they depend on changes.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use chrono::{Local, NaiveDate};
use serde_json::Value;

use super::snapshots::Snapshot;
use super::{COPY_INTERVAL, FILE_ROOTS, Roots, Tool, folder_client, merge::merge, safe_folder};
use crate::usage::{Config, ScanMode, UNREADABLE_OUTPUT, read_bytes, read_scanner};

/// A failed scan that took this long isn't tried again until the next copy.
const SLOW: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 5 });
/// How long a failure is reported when nothing asks again.
const FAILURE_AGE: Duration = Duration::from_secs(3600);
/// Enough for every page and range in use on one day.
const MAX_REPORTS: usize = 32;

#[derive(Clone)]
pub(super) struct Copy {
    pub snapshot: Arc<Snapshot>,
    pub reports: Arc<Reports>,
    /// The detection's own reports, so its failures don't count as missing usage.
    pub checks: Arc<Reports>,
}

/// A home whose logs are read in place.
#[derive(Clone)]
pub(super) struct Logs {
    pub home: PathBuf,
    pub tools: BTreeSet<Tool>,
    /// Its logs are read again when this changes.
    pub pass: u64,
    pub reports: Arc<Reports>,
}

impl Logs {
    /// The scanner finds the folders itself, so a tool with a redirected one is left out.
    fn clients(&self, config: &Config) -> String {
        let redirected = |tool: Tool| {
            let mut roots = FILE_ROOTS.iter().filter(|(owner, _)| *owner == tool);
            roots.any(|(_, path)| {
                fs::symlink_metadata(self.home.join(path)).is_ok()
                    && safe_folder(&self.home, path).is_none()
            })
        };
        #[cfg(windows)]
        if let Some(scope) = &config.agent_archive {
            return scope.clients_for(|tool| {
                config.tracks(tool) && self.tools.contains(&tool) && !redirected(tool)
            });
        }
        let tools = self.tools.iter().filter(|tool| config.tracks(**tool));
        let clients: Vec<_> = tools
            .filter(|tool| !redirected(**tool))
            .map(|tool| folder_client(*tool))
            .collect();
        clients.join(",")
    }
}

/// What a scan of one home reads.
struct Part<'a> {
    home: &'a Path,
    clients: String,
    /// A saved report is used while this is the same.
    revision: u64,
    reports: &'a Reports,
}

#[derive(Default)]
pub(super) struct Reports(Mutex<Saved>);

#[derive(Default)]
struct Saved {
    day: NaiveDate,
    reports: HashMap<Vec<OsString>, Report>,
    retry_at: Option<Instant>,
    /// The last request that failed with no earlier report to use.
    missing: Option<Instant>,
}

struct Report {
    revision: u64,
    prices: Vec<PriceFile>,
    json: Vec<u8>,
}

type PriceFile = (PathBuf, u64, Option<SystemTime>);

impl Reports {
    fn lock(&self) -> MutexGuard<'_, Saved> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn missing(&self) -> bool {
        self.lock()
            .missing
            .is_some_and(|at| at.elapsed() < FAILURE_AGE)
    }

    /// Skips the wait after a slow failure, but keeps the message.
    #[cfg(test)]
    pub(super) fn end_wait(&self) {
        self.lock().retry_at = None;
    }

    pub(super) fn retry(&self) {
        let mut saved = self.lock();
        saved.retry_at = None;
        saved.missing = None;
    }
}

/// The files the scanner prices tokens with.
fn price_files(cache: &Path) -> Vec<PriceFile> {
    let catalogs = fs::read_dir(cache.join("cache"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains("pricing"))
        .map(|entry| entry.path());
    let mut files: Vec<_> = catalogs
        .chain([cache.join("custom-pricing.json")])
        .filter_map(|path| {
            let meta = fs::metadata(&path).ok()?;
            Some((path, meta.len(), meta.modified().ok()))
        })
        .collect();
    files.sort_unstable();
    files
}

impl Part<'_> {
    /// The report for this home, or an earlier one from today if the scan fails.
    fn report(
        &self,
        config: &Config,
        arguments: &[OsString],
        prices: &[PriceFile],
        limit: u64,
        cancelled: &impl Fn() -> bool,
        mode: ScanMode,
    ) -> Result<Option<Value>, &'static str> {
        let scan = || {
            let mut command = Command::new(&config.scanner);
            command
                .args(arguments)
                .args(["--client", &self.clients, "--home"])
                .arg(self.home);
            read_scanner(
                config,
                command,
                &Roots::default(),
                limit,
                read_bytes,
                cancelled,
                mode,
            )
        };
        // A cached result can have a different client scope or predate the timeout.
        if mode == ScanMode::Isolated {
            let json = scan()?.map_err(|_| UNREADABLE_OUTPUT)?;
            return serde_json::from_slice(&json)
                .map(Some)
                .map_err(|_| UNREADABLE_OUTPUT);
        }
        let today = Local::now().date_naive();
        let wait = {
            let mut saved = self.reports.lock();
            if saved.day != today {
                saved.day = today;
                saved.reports.clear();
                saved.missing = None;
            }
            if let Some(report) = saved.reports.get(arguments)
                && report.revision == self.revision
                && report.prices == prices
            {
                return Ok(serde_json::from_slice(&report.json).ok());
            }
            saved.retry_at.is_some_and(|at| Instant::now() < at)
        };
        if !wait {
            let start = Instant::now();
            let scanned = scan();
            if cancelled() {
                return Err("The scanner stopped before returning a report.");
            }
            let mut saved = self.reports.lock();
            if let Ok(Ok(json)) = scanned
                && let Ok(value) = serde_json::from_slice(&json)
            {
                saved.retry_at = None;
                saved.missing = None;
                if saved.reports.len() >= MAX_REPORTS {
                    saved.reports.clear();
                }
                let report = Report {
                    revision: self.revision,
                    prices: prices.to_vec(),
                    json,
                };
                saved.reports.insert(arguments.to_vec(), report);
                return Ok(Some(value));
            }
            if start.elapsed() >= SLOW {
                saved.retry_at = Some(Instant::now() + COPY_INTERVAL);
            }
        }
        let mut saved = self.reports.lock();
        let earlier = saved
            .reports
            .get(arguments)
            .and_then(|report| serde_json::from_slice(&report.json).ok());
        if earlier.is_none() {
            saved.missing = Some(Instant::now());
        }
        Ok(earlier)
    }
}

/// Adds the WSL homes that the main scan left out to a report with the same arguments. Each
/// scan has a time limit of its own.
pub(in crate::usage) fn add_homes(
    config: &Config,
    arguments: &[OsString],
    wsl: &Roots,
    report: Vec<u8>,
    limit: u64,
    cancelled: &impl Fn() -> bool,
    mode: ScanMode,
) -> Result<Vec<u8>, &'static str> {
    let copies = wsl.copies.iter().map(|copy| Part {
        home: copy.snapshot.path(),
        clients: copy.snapshot.clients(config),
        revision: copy.snapshot.id,
        reports: &copy.reports,
    });
    let logs = wsl.homes.iter().filter(|_| wsl.apart).map(|logs| Part {
        home: &logs.home,
        clients: logs.clients(config),
        revision: logs.pass,
        reports: &logs.reports,
    });
    let parts: Vec<_> = copies
        .chain(logs)
        .filter(|part| !part.clients.is_empty())
        .collect();
    if parts.is_empty() {
        return Ok(report);
    }
    let prices = price_files(&config.cache);
    let mut merged = None;
    for part in parts {
        let Some(copied) = part.report(config, arguments, &prices, limit, cancelled, mode)? else {
            #[cfg(windows)]
            if config.agent_archive.is_some() {
                return Err("The scanner could not finish reading the staged WSL usage.");
            }
            continue;
        };
        if merged.is_none() {
            let base = serde_json::from_slice(&report)
                .map_err(|_| "The scanner returned an unreadable report.")?;
            merged = Some(base);
        }
        if let Some(merged) = &mut merged {
            #[cfg(windows)]
            if (config.agent_archive.is_some() || mode == ScanMode::Isolated)
                && !super::merge::same_report(merged, &copied)
            {
                return Err("Tokscale returned incomplete WSL usage ranges.");
            }
            merge(merged, copied);
        }
    }
    match merged {
        Some(merged) => serde_json::to_vec(&merged)
            .map_err(|_| "Could not add WSL usage to the scanner report."),
        None => Ok(report),
    }
}
