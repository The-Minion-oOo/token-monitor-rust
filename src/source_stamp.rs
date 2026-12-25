use crate::hub_wire::local_zone;
use crate::scanner_report::{Tool, cc_mirror_projects, claude_desktop_roots, transcript_roots};
use chrono::{Local, NaiveDate};
use std::ffi::OsString;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A scan is due after this long, in case a source outside the known folders changed.
pub(crate) const LONGEST_SKIP: Duration = Duration::from_secs(30 * 60);

/// The folders the scanner reads for Codex and Claude.
#[derive(Clone, Default)]
pub(crate) struct Sources {
    roots: Vec<PathBuf>,
    home: PathBuf,
}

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
        for app in [".config", "Library/Application Support"] {
            roots.push(home.join(app).join("tokscale/headless/codex"));
        }
        roots.extend(claude_desktop_roots(&home));
        Self { roots, home }
    }

    /// Reads names, sizes and times. Only the small files that name cc-mirror's folders are
    /// opened.
    pub(crate) fn stamp(&self) -> Stamp {
        Stamp {
            at: Instant::now(),
            day: Local::now().date_naive(),
            zone: local_zone(),
            files: self
                .roots
                .iter()
                .map(|root| folder(root))
                .chain(
                    cc_mirror_projects(&self.home).map(|(settings, projects)| {
                        file(&settings).wrapping_add(folder(&projects))
                    }),
                )
                .fold(0, u64::wrapping_add),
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
        sum.wrapping_add(file(&path))
    })
}

fn file(path: &Path) -> u64 {
    let state = fs::metadata(path).ok();
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    state
        .map(|meta| (meta.len(), meta.modified().ok()))
        .hash(&mut hash);
    hash.finish()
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
        let elsewhere = home.path().join("cc mirror elsewhere");
        for (variant, settings) in [
            ("plain", serde_json::json!({"provider": "generated"})),
            ("beside", serde_json::json!({"configDir": "own"})),
            (
                "home",
                serde_json::json!({"configDir": "~/cc mirror at home"}),
            ),
            ("elsewhere", serde_json::json!({"configDir": elsewhere})),
        ] {
            let folder = home.path().join(".cc-mirror").join(variant);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("variant.json"), settings.to_string()).unwrap();
        }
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
            ".cc-mirror/plain/config/projects/generated/session.jsonl",
            ".cc-mirror/beside/own/projects/generated/session.jsonl",
            "cc mirror at home/projects/generated/session.jsonl",
            "cc mirror elsewhere/projects/generated/session.jsonl",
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
            ".cc-mirror/elsewhere/config/projects/generated/session.jsonl",
            ".cc-mirror/unknown/config/projects/generated/session.jsonl",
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

    #[cfg(unix)]
    #[test]
    fn a_linked_cc_mirror_variant_is_checked_as_well() {
        let home = tempfile::tempdir().unwrap();
        let variant = home.path().join("variant");
        let logs = variant.join("config/projects/generated");
        fs::create_dir_all(&logs).unwrap();
        fs::write(variant.join("variant.json"), "{}").unwrap();
        fs::create_dir(home.path().join(".cc-mirror")).unwrap();
        std::os::unix::fs::symlink(&variant, home.path().join(".cc-mirror/linked")).unwrap();
        let sources = Sources::from_env(|key| (key == "HOME").then(|| home.path().into()));
        let before = sources.stamp();
        fs::write(logs.join("session.jsonl"), "{}\n").unwrap();
        assert!(!before.covers(&sources.stamp(), LONGEST_SKIP));
    }

    #[test]
    fn a_new_day_a_new_zone_or_a_long_wait_needs_a_scan() {
        let known = Sources::default().stamp();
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
