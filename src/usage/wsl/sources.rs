//! WSL files the scanner only reads from inside a home folder, so they need a local copy.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::usage::Tool;

pub(super) struct Source {
    pub tool: Tool,
    /// Folder below the Linux home. A `*` stands for every folder at that level.
    pub root: String,
    /// Folder below the copied home, where it differs.
    pub target: Option<&'static str>,
    /// The folder belongs to this tool alone, so all of its subfolders are read and
    /// finding it means the tool is installed.
    pub dedicated: bool,
    /// Claude Code's own logs, which are normally read in place.
    pub claude_code: bool,
    pub matches: fn(&Path) -> bool,
}

impl Source {
    /// Where the file copied to `target` came from, if it can be one of this source's.
    pub fn origin(&self, target: &Path) -> Option<PathBuf> {
        let below = match self.target {
            Some(folder) => Path::new(&self.root).join(target.strip_prefix(folder).ok()?),
            None => target.to_owned(),
        };
        let mut parts = below.iter();
        let inside = self
            .root
            .split('/')
            .all(|part| parts.next().is_some_and(|own| part == "*" || own == part));
        let rest = parts.count();
        let fits = inside && (rest == 1 || self.dedicated && rest > 1) && (self.matches)(&below);
        fits.then_some(below)
    }
}

const APP_FOLDERS: [&str; 3] = [".config", "Library/Application Support", "AppData/Roaming"];

fn name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extensions.contains(&extension))
}

pub(super) fn is_database(path: &Path) -> bool {
    has_extension(path, &["db", "sqlite", "sqlite3"])
}

/// Whether new records are only added at the end.
pub(super) fn is_log(path: &Path) -> bool {
    let compressed = has_extension(path, &["zst", "zstd"]);
    name(path).contains(".jsonl") && !compressed
        || has_extension(path, &["ndjson", "log"])
        || hermes_log(path)
}

fn json(path: &Path) -> bool {
    has_extension(path, &["json"])
}

fn jsonl(path: &Path) -> bool {
    has_extension(path, &["jsonl"])
}

fn claude_log(path: &Path) -> bool {
    jsonl(path) || name(path).ends_with(".jsonl.zst")
}

fn channel_database(path: &Path, base: &str) -> bool {
    name(path)
        .strip_suffix(".db")
        .and_then(|name| name.strip_prefix(base))
        .is_some_and(|channel| channel.is_empty() || channel.starts_with('-'))
}

fn hermes_database(path: &Path) -> bool {
    name(path) == "state.db"
}

/// Hermes logs each call, which dates the totals held in its database.
fn hermes_log(path: &Path) -> bool {
    name(path).starts_with("agent.log")
}

/// Every source, grouped by tool. Claude is last because its logs can be large.
pub(super) fn all() -> &'static [Source] {
    static SOURCES: OnceLock<Vec<Source>> = OnceLock::new();
    SOURCES.get_or_init(build)
}

fn build() -> Vec<Source> {
    use Tool::*;
    let file = |tool, root: &str, matches| Source {
        tool,
        root: root.to_owned(),
        target: None,
        dedicated: false,
        claude_code: false,
        matches,
    };
    let tree = |tool, root: &str, matches| Source {
        dedicated: true,
        ..file(tool, root, matches)
    };
    let mut sources = vec![
        file(OpenCode, ".local/share/opencode", |path| {
            channel_database(path, "opencode")
        }),
        file(OpenCode, ".local/share/opencode/storage/message/*", json),
        file(Hermes, ".hermes", hermes_database),
        file(Hermes, ".hermes/logs", hermes_log),
        file(Hermes, ".hermes/profiles/*", hermes_database),
        file(Hermes, ".hermes/profiles/*/logs", hermes_log),
        Source {
            // A saved export is read only when the live database isn't there.
            target: Some(".hermes"),
            ..file(
                Hermes,
                ".local/share/token-monitor-rust/sqlite-export/hermes",
                hermes_database,
            )
        },
        file(Kilo, ".local/share/kilo", |path| name(path) == "kilo.db"),
        file(Zed, ".local/share/zed/threads", |path| {
            name(path) == "threads.db"
        }),
        file(Kiro, ".local/share/kiro-cli", |path| {
            name(path) == "data.sqlite3"
        }),
        tree(Kiro, ".kiro/sessions", |path| {
            has_extension(path, &["json", "jsonl"]) && !path.iter().any(|part| part == "snapshots")
        }),
        file(Zcode, ".zcode/cli/db", |path| name(path) == "db.sqlite"),
        tree(Zcode, ".zcode/projects", jsonl),
        file(Mimo, ".local/share/mimocode", |path| {
            channel_database(path, "mimocode")
        }),
        file(Unsloth, ".unsloth/studio", |path| name(path) == "studio.db"),
        tree(Cline, ".cline/data/sessions", json),
        file(Copilot, ".copilot", |path| {
            matches!(name(path), "data.db" | "session-store.db")
        }),
        file(Copilot, ".copilot/session-state", jsonl),
        file(Copilot, ".copilot/session-state/*", |path| {
            jsonl(path) || name(path) == "workspace.yaml"
        }),
        tree(Copilot, ".copilot/otel", jsonl),
        Source {
            // The scanner keeps this cache in its Windows settings folder.
            target: Some("AppData/Roaming/tokscale/amp-cache/threads"),
            ..tree(Amp, ".config/tokscale/amp-cache/threads", json)
        },
        tree(Amp, ".local/share/amp/threads", json),
    ];
    for base in [".local/share/goose", ".local/share/Block/goose"] {
        sources.push(file(Goose, &format!("{base}/sessions"), |path| {
            name(path) == "sessions.db"
        }));
    }
    for app in ["-cli", "-acp", "", "-ide", "-insiders"] {
        let app = format!(".gemini/antigravity{app}");
        let databases = format!("{app}/conversations");
        sources.push(tree(Antigravity, &databases, is_database));
        // A conversation can have a transcript and no database.
        let transcripts = format!("{app}/brain/*/.system_generated/logs");
        sources.push(file(Antigravity, &transcripts, |path| {
            name(path) == "transcript.jsonl"
        }));
    }
    for base in [".openclaw", ".clawdbot", ".moltbot", ".moldbot"] {
        sources.push(file(OpenClaw, &format!("{base}/agents/*/agent"), |path| {
            name(path) == "openclaw-agent.sqlite"
        }));
        sources.push(tree(OpenClaw, &format!("{base}/agents"), |path| {
            name(path).contains(".jsonl")
        }));
    }
    for base in [".workbuddy", ".workbuddy-ai"] {
        sources.push(file(WorkBuddy, base, |path| name(path) == "workbuddy.db"));
        sources.push(tree(WorkBuddy, &format!("{base}/projects"), jsonl));
    }
    for base in [".local/share", "AppData/Roaming"] {
        sources.push(file(Devin, &format!("{base}/devin/cli"), |path| {
            name(path) == "sessions.db"
        }));
        let sessions = format!("{base}/devin/cli/sessions/*");
        sources.push(file(Devin, &sessions, |path| {
            matches!(name(path), "log.jsonl" | "meta.json")
        }));
    }
    for base in APP_FOLDERS {
        for app in ["Devin", "devin"] {
            for store in ["acp-events", "acp-messages"] {
                let root = format!("{base}/{app}/User/{store}");
                sources.push(tree(Devin, &root, |path| {
                    has_extension(path, &["ndjson", "db"])
                }));
            }
        }
        for app in ["Kiro", "kiro"] {
            let root = format!("{base}/{app}/User/globalStorage/kiro.kiroagent");
            sources.push(tree(Kiro, &root, |path| {
                path.extension().is_none() || has_extension(path, &["chat", "json"])
            }));
        }
        let code = format!("{base}/Code/User");
        sources.push(file(
            Copilot,
            &format!("{code}/workspaceStorage/*"),
            |path| name(path) == "workspace.json",
        ));
        for chats in [
            "workspaceStorage/*/chatSessions",
            "globalStorage/emptyWindowChatSessions",
        ] {
            sources.push(file(Copilot, &format!("{code}/{chats}"), jsonl));
        }
        for store in ["local-agent-mode-sessions", "claude-code-sessions"] {
            sources.push(tree(Claude, &format!("{base}/Claude/{store}"), |path| {
                claude_log(path) && path.iter().any(|part| part == ".claude")
            }));
        }
        for store in ["leveldb", "blob"] {
            let root = format!("{base}/Claude/IndexedDB/https_claude.ai_0.indexeddb.{store}");
            sources.push(tree(Claude, &root, |path| name(path) != "LOCK"));
        }
    }
    for folder in ["projects", "transcripts"] {
        sources.push(Source {
            claude_code: true,
            ..tree(Claude, &format!(".claude/{folder}"), claude_log)
        });
    }
    sources.sort_by_key(|source| (source.tool == Claude, source.tool.index()));
    sources
}

/// The scanner clients that read a copied home. Host-side caches are left out.
pub(super) fn scanner_clients(tool: Tool) -> &'static str {
    match tool {
        Tool::Antigravity => "antigravity-cli,antigravity-extension",
        Tool::Devin => "devin-cli,devin-desktop",
        Tool::Mimo => "micode,micode-desktop",
        _ => tool.scanner_id(),
    }
}

/// The scanner client for a folder read in place. Kilo's extension tasks have their own.
pub(in crate::usage) fn folder_client(tool: Tool) -> &'static str {
    match tool {
        Tool::Kilo => "kilocode",
        _ => tool.scanner_id(),
    }
}
