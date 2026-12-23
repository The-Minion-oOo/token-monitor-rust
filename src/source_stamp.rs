use crate::hub_wire::local_zone;
use crate::scanner_report::{Tool, retry_after, transcript_roots};
use chrono::{Local, NaiveDate};
use std::ffi::OsString;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// A scan is due after this long, in case a source outside the known folders changed.
const LONGEST_SKIP: Duration = Duration::from_secs(30 * 60);

/// The folders the scanner reads for Codex and Claude.
pub(crate) struct Sources(Vec<PathBuf>);

/// The state of every source file before a scan.
#[derive(Clone)]
pub(crate) struct Stamp {
    at: Instant,
    day: NaiveDate,
    zone: Option<String>,
    files: u64,
}

impl Stamp {
    /// Whether a scan now would end like the one after `self`, which counts for `valid`.
    pub(crate) fn covers(&self, now: &Self, valid: Duration) -> bool {
        (self.day, &self.zone, self.files) == (now.day, &now.zone, now.files)
            && now.at.saturating_duration_since(self.at) < valid
    }
}

impl Sources {
    pub(crate) fn from_env(var: impl Fn(&str) -> Option<OsString>) -> Self {
        let path = |key| {
            var(key)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let home = path("HOME")
            .or_else(|| path("USERPROFILE"))
            .unwrap_or_default();
        let codex = path("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
        let claude = path("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"));
        let mut roots: Vec<_> = transcript_roots(&codex, &claude)
            .into_iter()
            .map(|(_, root): (Tool, PathBuf)| root)
            .collect();
        roots.push(home.join(".cc-mirror"));
        for app in [".config", "Library/Application Support"] {
            roots.push(home.join(app).join("tokscale/headless/codex"));
        }
        for app in [
            "Library/Application Support/Claude",
            "AppData/Roaming/Claude",
            ".config/Claude",
        ] {
            roots.extend(
                [
                    "local-agent-mode-sessions",
                    "claude-code-sessions",
                    "IndexedDB/https_claude.ai_0.indexeddb.leveldb",
                    "IndexedDB/https_claude.ai_0.indexeddb.blob",
                ]
                .map(|name| home.join(app).join(name)),
            );
        }
        Self(roots)
    }

    /// Reads names, sizes and times only. No file is opened.
    pub(crate) fn stamp(&self) -> Stamp {
        Stamp {
            at: Instant::now(),
            day: Local::now().date_naive(),
            zone: local_zone(),
            files: self
                .0
                .iter()
                .fold(0, |sum, root| sum.wrapping_add(folder(root))),
        }
    }
}

/// Adds up one hash per file, so the order the system lists them in does not matter.
fn folder(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries.flatten().fold(0, |sum: u64, entry| {
        let path = entry.path();
        // The scanner does not follow linked folders either.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            return sum.wrapping_add(folder(&path));
        }
        let state = fs::metadata(&path).ok();
        let mut hash = DefaultHasher::new();
        path.hash(&mut hash);
        state
            .map(|meta| (meta.len(), meta.modified().ok()))
            .hash(&mut hash);
        sum.wrapping_add(hash.finish())
    })
}

/// Checks the sources at every interval and scans them when they changed or a refresh is asked
/// for. `scan` also tells whether its result is complete. If it is not, the next scans of the
/// same files wait longer each time. `publish` receives nothing for a check that confirms the
/// last usage, and returns false once nobody listens.
pub(crate) async fn collect<T>(
    sources: &Sources,
    mut scan: impl AsyncFnMut() -> io::Result<(T, bool)>,
    mut refresh: mpsc::Receiver<()>,
    mut publish: impl FnMut(io::Result<Option<T>>) -> bool,
    interval: Duration,
) {
    let mut scanned: Option<(Stamp, Duration)> = None;
    let mut failures = 0;
    let mut failed = false;
    loop {
        // Read before the scan, so usage written during it counts as a change.
        let stamp = sources.stamp();
        let known = scanned
            .as_ref()
            .is_some_and(|(last, valid)| last.covers(&stamp, *valid));
        let update = if known {
            (!failed).then_some(Ok(None))
        } else {
            let result = scan().await;
            failed = result.is_err();
            let valid = if matches!(result, Ok((_, true))) {
                failures = 0;
                LONGEST_SKIP
            } else {
                failures += 1;
                retry_after(interval, failures).min(LONGEST_SKIP)
            };
            scanned = Some((stamp, valid));
            Some(result.map(|(usage, _)| Some(usage)))
        };
        if update.is_some_and(|update| !publish(update)) {
            return;
        }
        tokio::select! {
            biased;
            _ = refresh.recv() => scanned = None,
            _ = tokio::time::sleep(interval) => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_a_change_to_what_the_scanner_reads_needs_another_scan() {
        let home = tempfile::tempdir().unwrap();
        let codex = home.path().join("other codex");
        let sources = Sources::from_env(|key| match key {
            "HOME" => Some(home.path().into()),
            "CODEX_HOME" => Some(codex.clone().into()),
            _ => None,
        });
        let empty = sources.stamp();
        assert!(empty.covers(&sources.stamp(), LONGEST_SKIP));

        let mut known = empty;
        let mut changed = |step: &str| {
            let next = sources.stamp();
            assert!(!known.covers(&next, LONGEST_SKIP), "{step}");
            assert!(next.covers(&sources.stamp(), LONGEST_SKIP), "{step}");
            known = next;
        };
        for file in [
            "other codex/sessions/2026/12/23/rollout-a.jsonl",
            "other codex/archived_sessions/rollout-b.jsonl",
            ".claude/projects/generated/session.jsonl",
            ".claude/transcripts/session.jsonl",
            ".cc-mirror/generated/config/projects/generated/session.jsonl",
            ".config/tokscale/headless/codex/run.jsonl",
            "Library/Application Support/Claude/local-agent-mode-sessions/a/b.jsonl",
            ".config/Claude/IndexedDB/https_claude.ai_0.indexeddb.leveldb/000003.log",
        ] {
            let path = home.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "{}\n").unwrap();
            changed(file);
            let mut log = fs::OpenOptions::new().append(true).open(&path).unwrap();
            log.write_all(b"{}\n").unwrap();
            drop(log);
            changed(file);
        }
        let log = home.path().join(".claude/transcripts/session.jsonl");
        fs::rename(&log, log.with_file_name("renamed.jsonl")).unwrap();
        changed("a rename");
        fs::remove_file(log.with_file_name("renamed.jsonl")).unwrap();
        changed("a removal");

        for file in [
            ".codex/sessions/unused.jsonl",
            ".claude/history.jsonl",
            "notes.txt",
        ] {
            let path = home.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}\n").unwrap();
        }
        assert!(known.covers(&sources.stamp(), LONGEST_SKIP));
    }

    #[test]
    fn quiet_sources_are_scanned_once_until_a_change_a_refresh_or_a_failure() {
        let home = tempfile::tempdir().unwrap();
        let logs = home.path().join(".claude/projects");
        fs::create_dir_all(&logs).unwrap();
        let sources = Sources::from_env(|key| (key == "HOME").then(|| home.path().into()));
        let (ask, refresh) = mpsc::channel(1);
        let mut scans = 0;
        let mut seen = Vec::new();
        let scan = async || {
            scans += 1;
            match scans {
                // Without prices a check tries again soon, and so it does after a failure.
                1 => Ok((scans, false)),
                2 => Err(io::Error::other("generated failure")),
                _ => Ok((scans, true)),
            }
        };
        let publish = |update: io::Result<Option<u32>>| {
            seen.push(update.unwrap_or(Some(0)));
            match seen.len() {
                6 => fs::write(logs.join("session.jsonl"), "{}\n").unwrap(),
                8 => ask.try_send(()).unwrap(),
                _ => (),
            }
            seen.len() < 10
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(collect(
                &sources,
                scan,
                refresh,
                publish,
                Duration::from_millis(1),
            ));
        let quiet = None;
        assert_eq!(
            seen,
            [
                Some(1),
                Some(0),
                Some(3),
                quiet,
                quiet,
                quiet,
                Some(4),
                quiet,
                Some(5),
                quiet
            ]
        );
    }

    #[test]
    fn a_scan_that_keeps_failing_is_repeated_less_and_less() {
        let (_ask, refresh) = mpsc::channel(1);
        let interval = Duration::from_millis(20);
        let started = Instant::now();
        let mut failures = 0;
        let publish = |update: io::Result<Option<()>>| {
            assert!(update.is_err());
            failures += 1;
            failures < 4
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(collect(
                &Sources(Vec::new()),
                async || Err(io::Error::other("generated format")),
                refresh,
                publish,
                interval,
            ));
        assert!(started.elapsed() >= interval * (1 + 2 + 4));
    }

    #[test]
    fn a_new_day_a_new_zone_or_a_long_wait_needs_a_scan() {
        let known = Sources(Vec::new()).stamp();
        let later = |change: fn(&mut Stamp)| {
            let mut now = known.clone();
            change(&mut now);
            known.covers(&now, LONGEST_SKIP)
        };
        assert!(later(|now| now.at += LONGEST_SKIP - Duration::from_secs(1)));
        assert!(!later(|now| now.at += LONGEST_SKIP));
        assert!(!later(|now| now.day = now.day.succ_opt().unwrap()));
        assert!(!later(|now| now.zone = Some("Generated/Zone".into())));
    }
}
