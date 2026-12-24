//! Scanner reports for copied WSL homes, kept until something they depend on changes.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use chrono::{Local, NaiveDate};
use serde_json::Value;

use super::snapshots::Snapshot;
use super::{COPY_INTERVAL, Roots, merge::merge};
use crate::usage::{Config, read_bytes, read_scanner};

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
    snapshot: u64,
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

impl Copy {
    /// The report for this home, or an earlier one from today if the scan fails.
    fn report(
        &self,
        config: &Config,
        arguments: &[OsString],
        prices: &[PriceFile],
        limit: u64,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<Value>, &'static str> {
        let today = Local::now().date_naive();
        let wait = {
            let mut saved = self.reports.lock();
            if saved.day != today {
                saved.day = today;
                saved.reports.clear();
                saved.missing = None;
            }
            if let Some(report) = saved.reports.get(arguments)
                && report.snapshot == self.snapshot.id
                && report.prices == prices
            {
                return Ok(serde_json::from_slice(&report.json).ok());
            }
            saved.retry_at.is_some_and(|at| Instant::now() < at)
        };
        if !wait {
            let start = Instant::now();
            let mut command = Command::new(&config.scanner);
            command
                .args(arguments)
                .args(["--client", &self.snapshot.clients(config), "--home"])
                .arg(self.snapshot.path());
            let roots = Roots::default();
            let scanned = read_scanner(config, command, &roots, limit, read_bytes, cancelled);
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
                    snapshot: self.snapshot.id,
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

/// Adds each copied WSL home to a report that the scanner made with the same arguments.
pub(in crate::usage) fn add_copies(
    config: &Config,
    arguments: &[OsString],
    wsl: &Roots,
    report: Vec<u8>,
    limit: u64,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    if wsl.copies.is_empty() {
        return Ok(report);
    }
    let prices = price_files(&config.cache);
    let mut merged = None;
    for copy in &wsl.copies {
        if copy.snapshot.clients(config).is_empty() {
            continue;
        }
        let Some(copied) = copy.report(config, arguments, &prices, limit, cancelled)? else {
            continue;
        };
        if merged.is_none() {
            let base = serde_json::from_slice(&report)
                .map_err(|_| "The scanner returned an unreadable report.")?;
            merged = Some(base);
        }
        if let Some(merged) = &mut merged {
            merge(merged, copied);
        }
    }
    match merged {
        Some(merged) => serde_json::to_vec(&merged)
            .map_err(|_| "Could not add WSL usage to the scanner report."),
        None => Ok(report),
    }
}
