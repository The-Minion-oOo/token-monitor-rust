//! Finds Claude Code sessions that OpenCode ran on this computer.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::Config;
use super::wsl::RunningDistributions;
use crate::history::Claim;
use crate::transcripts::{ClaudeSession, claude_sessions_of};

/// Where the scanner saves the Claude Code sessions it left out, one file per database.
const LISTS: &str = "cache/opencode-claude-agent-claims";
const LIST_LIMIT: u64 = 4 * 1024 * 1024;
const MAX_LISTS: usize = 32;
const LOOKUP_TIME: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct OpenCodeClaims {
    databases: Vec<PathBuf>,
    lists: Vec<String>,
    /// Pairs already looked up, and whether OpenCode ran that session.
    known: BTreeMap<ClaudeSession, bool>,
    deadline: Option<Instant>,
}

impl OpenCodeClaims {
    /// Reads the scanner's small lists again, after a scan.
    pub(super) fn refresh(&mut self, config: &Config) {
        self.lists = lists(&config.cache.join(LISTS));
        self.databases = config.opencode_databases();
        self.deadline = Some(Instant::now() + LOOKUP_TIME);
    }

    #[cfg(test)]
    pub(super) fn fixture(database: PathBuf, list: &str) -> Self {
        Self {
            databases: vec![database],
            lists: vec![list.to_owned()],
            known: BTreeMap::new(),
            deadline: Some(Instant::now() + Duration::from_secs(60)),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lists.is_empty()
    }

    /// Pairs Claude Code sessions that the scan left out with OpenCode's. Only the
    /// messages of these OpenCode sessions are read, once, and only for a listed session.
    pub(crate) fn find(&mut self, claude: &[&str], opencode: &[&str]) -> Vec<Claim> {
        // A distribution can have stopped since the databases were listed.
        self.find_in(claude, opencode, &RunningDistributions::default())
    }

    pub(super) fn find_in(
        &mut self,
        claude: &[&str],
        opencode: &[&str],
        running: &RunningDistributions,
    ) -> Vec<Claim> {
        let claimed: Vec<_> = claude
            .iter()
            .filter(|id| self.lists.iter().any(|list| list.contains(**id)))
            .collect();
        let pair = |claude: &str, opencode: &str| ClaudeSession {
            claude: claude.to_owned(),
            opencode: opencode.to_owned(),
        };
        let unknown: BTreeSet<_> = opencode
            .iter()
            .copied()
            .filter(|opencode| {
                claimed
                    .iter()
                    .any(|claude| !self.known.contains_key(&pair(claude, opencode)))
            })
            .collect();
        if !unknown.is_empty() {
            let late = || self.deadline.is_none_or(|end| Instant::now() >= end);
            let mut found = BTreeSet::new();
            let mut complete = true;
            for path in &self.databases {
                if late() || !running.reaches(path) {
                    complete = false;
                    continue;
                }
                let (sessions, read) = claude_sessions_of(path, &unknown, late);
                found.extend(sessions);
                complete &= read;
            }
            for claude in &claimed {
                for opencode in &unknown {
                    let pair = pair(claude, opencode);
                    let ran = found.contains(&pair);
                    if ran || complete {
                        self.known.insert(pair, ran);
                    }
                }
            }
        }
        let mut claims = Vec::new();
        for claude in &claimed {
            for opencode in opencode {
                let session = pair(claude, opencode);
                if self.known.get(&session) == Some(&true) {
                    claims.push(Claim {
                        session,
                        by_opencode: true,
                    });
                }
            }
        }
        claims
    }
}

/// The scanner's lists of the Claude Code sessions that OpenCode ran.
pub(super) fn claimed(config: &Config) -> Vec<String> {
    lists(&config.cache.join(LISTS))
}

fn lists(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "bin"))
        .take(MAX_LISTS)
        .filter_map(|path| {
            let mut bytes = Vec::new();
            let file = File::open(path).ok()?;
            file.take(LIST_LIMIT).read_to_end(&mut bytes).ok()?;
            // The session IDs are plain text between binary lengths.
            Some(String::from_utf8_lossy(&bytes).into_owned())
        })
        .collect()
}
