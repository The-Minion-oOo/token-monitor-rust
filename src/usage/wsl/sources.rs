//! WSL files the scanner only reads from inside a home folder, so they need a local copy.

use std::path::Path;
use std::sync::OnceLock;

use crate::usage::Tool;

pub(super) struct Source {
    pub tool: Tool,
    /// Location below the Linux home.
    pub root: String,
    /// Location below the copied home, where it differs.
    pub target: Option<&'static str>,
    /// How many folders deep a file can be.
    pub depth: usize,
    /// Copied only alongside another source for the same tool. The scanner removes
    /// duplicates between the two, so they have to be read in the same run.
    pub shared: bool,
    pub matches: fn(&Path) -> bool,
}

impl Source {
    fn shared(mut self) -> Self {
        self.shared = true;
        self
    }

    /// Whether the folder itself shows that the tool is installed.
    pub(super) fn only_sessions(&self) -> bool {
        !self.shared && self.depth == ANY
    }
}

const ANY: usize = 16;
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

fn json(path: &Path) -> bool {
    has_extension(path, &["json"])
}

fn jsonl(path: &Path) -> bool {
    has_extension(path, &["jsonl"])
}

fn channel_database(path: &Path, base: &str) -> bool {
    name(path)
        .strip_suffix(".db")
        .and_then(|name| name.strip_prefix(base))
        .is_some_and(|channel| channel.is_empty() || channel.starts_with('-'))
}

fn hermes(path: &Path) -> bool {
    let parts: Vec<_> = path.iter().filter_map(|part| part.to_str()).collect();
    let own = match parts.as_slice() {
        ["profiles", _, rest @ ..] => rest,
        all => all,
    };
    match own {
        ["state.db"] => true,
        // Hermes logs each call, which dates the totals held in the database.
        ["logs", file] => file.starts_with("agent.log"),
        _ => false,
    }
}

pub(super) fn all() -> &'static [Source] {
    static SOURCES: OnceLock<Vec<Source>> = OnceLock::new();
    SOURCES.get_or_init(build)
}

fn build() -> Vec<Source> {
    let source = |tool, root: &str, depth, matches| Source {
        tool,
        root: root.to_owned(),
        target: None,
        depth,
        shared: false,
        matches,
    };
    let mut sources = vec![
        source(Tool::OpenCode, ".local/share/opencode", 1, |path| {
            channel_database(path, "opencode")
        }),
        source(
            Tool::OpenCode,
            ".local/share/opencode/storage/message",
            2,
            json,
        )
        .shared(),
        source(Tool::Hermes, ".hermes", 4, hermes),
        Source {
            // A saved export is read only when the live database isn't there.
            target: Some(".hermes"),
            ..source(
                Tool::Hermes,
                ".local/share/token-monitor-rust/sqlite-export/hermes",
                1,
                |path| name(path) == "state.db",
            )
        },
        source(Tool::Goose, ".local/share/goose/sessions", 1, |path| {
            name(path) == "sessions.db"
        }),
        source(
            Tool::Goose,
            ".local/share/Block/goose/sessions",
            1,
            |path| name(path) == "sessions.db",
        ),
        source(Tool::Kilo, ".local/share/kilo", 1, |path| {
            name(path) == "kilo.db"
        }),
        source(Tool::Zed, ".local/share/zed/threads", 1, |path| {
            name(path) == "threads.db"
        }),
        source(Tool::Kiro, ".local/share/kiro-cli", 1, |path| {
            name(path) == "data.sqlite3"
        }),
        source(Tool::Kiro, ".kiro/sessions", ANY, |path| {
            has_extension(path, &["json", "jsonl"]) && !path.iter().any(|part| part == "snapshots")
        })
        .shared(),
        source(Tool::Zcode, ".zcode/cli/db", 1, |path| {
            name(path) == "db.sqlite"
        }),
        source(Tool::Zcode, ".zcode/projects", ANY, jsonl).shared(),
        source(Tool::Mimo, ".local/share/mimocode", 1, |path| {
            channel_database(path, "mimocode")
        }),
        source(Tool::Unsloth, ".unsloth/studio", 1, |path| {
            name(path) == "studio.db"
        }),
        source(Tool::Cline, ".cline/data/sessions", ANY, json),
        source(Tool::Copilot, ".copilot", 1, |path| {
            matches!(name(path), "data.db" | "session-store.db")
        }),
        source(Tool::Copilot, ".copilot/session-state", 2, |path| {
            jsonl(path) || name(path) == "workspace.yaml"
        }),
        source(Tool::Copilot, ".copilot/otel", ANY, jsonl).shared(),
        Source {
            // The scanner keeps this cache in its Windows settings folder.
            target: Some("AppData/Roaming/tokscale/amp-cache/threads"),
            ..source(Tool::Amp, ".config/tokscale/amp-cache/threads", ANY, json)
        },
        source(Tool::Amp, ".local/share/amp/threads", ANY, json).shared(),
    ];
    for app in ["antigravity-cli", "antigravity"] {
        let root = format!(".gemini/{app}/conversations");
        sources.push(source(Tool::Antigravity, &root, ANY, is_database));
    }
    for base in [".openclaw", ".clawdbot", ".moltbot", ".moldbot"] {
        let root = format!("{base}/agents");
        sources.push(source(Tool::OpenClaw, &root, 3, |path| {
            path.ends_with("agent/openclaw-agent.sqlite")
        }));
        let transcripts = source(Tool::OpenClaw, &root, ANY, |path| {
            name(path).contains(".jsonl")
        });
        sources.push(transcripts.shared());
    }
    for base in [".workbuddy", ".workbuddy-ai"] {
        sources.push(source(Tool::WorkBuddy, base, 1, |path| {
            name(path) == "workbuddy.db"
        }));
        let root = format!("{base}/projects");
        sources.push(source(Tool::WorkBuddy, &root, ANY, jsonl).shared());
    }
    for base in [".local/share", "AppData/Roaming"] {
        let root = format!("{base}/devin/cli");
        sources.push(source(Tool::Devin, &root, 4, |path| {
            matches!(name(path), "sessions.db" | "log.jsonl" | "meta.json")
        }));
    }
    for base in APP_FOLDERS {
        for app in ["Devin", "devin"] {
            for store in ["acp-events", "acp-messages"] {
                let root = format!("{base}/{app}/User/{store}");
                sources.push(source(Tool::Devin, &root, ANY, |path| {
                    has_extension(path, &["ndjson", "db"])
                }));
            }
        }
        for app in ["Kiro", "kiro"] {
            let root = format!("{base}/{app}/User/globalStorage/kiro.kiroagent");
            sources.push(source(Tool::Kiro, &root, ANY, |path| {
                path.extension().is_none() || has_extension(path, &["chat", "json"])
            }));
        }
        let chats = format!("{base}/Code/User/workspaceStorage");
        sources.push(source(Tool::Copilot, &chats, 3, |path| {
            let parts: Vec<_> = path.iter().skip(1).collect();
            match parts.as_slice() {
                [file] => *file == "workspace.json",
                [folder, _] => *folder == "chatSessions" && jsonl(path),
                _ => false,
            }
        }));
        let empty = format!("{base}/Code/User/globalStorage/emptyWindowChatSessions");
        sources.push(source(Tool::Copilot, &empty, 1, jsonl));
        let claude = format!("{base}/Claude");
        for store in ["local-agent-mode-sessions", "claude-code-sessions"] {
            let root = format!("{claude}/{store}");
            sources.push(source(Tool::Claude, &root, ANY, |path| {
                jsonl(path) && path.iter().any(|part| part == ".claude")
            }));
        }
        for store in ["leveldb", "blob"] {
            let root = format!("{claude}/IndexedDB/https_claude.ai_0.indexeddb.{store}");
            sources.push(source(Tool::Claude, &root, ANY, |path| {
                name(path) != "LOCK"
            }));
        }
    }
    for folder in ["projects", "transcripts"] {
        let root = format!(".claude/{folder}");
        sources.push(source(Tool::Claude, &root, ANY, jsonl).shared());
    }
    // Claude is last because its transcripts can use most of the copy limit.
    sources.sort_by_key(|source| (source.tool == Tool::Claude, source.tool.index()));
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
