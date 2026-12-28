use super::{STAGING, component, safe_ancestors, safe_dir};
use crate::transcripts::ordinary;
use crate::usage::source_paths::minimax_profile;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

pub(super) const PREFIX: &str = "minimax-";
const SESSION_PATH: &str = "v2/sessions";
const DAY_PATH: &str = "v2/sessions/0000/00/00";
const MAX_HOME_ENTRIES: usize = 512;
const MAX_STORE_ENTRIES: usize = 16_384;
const MAX_SNAPSHOT_ENTRIES: usize = 512;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_SCAN_BYTES: u64 = 256 * 1024 * 1024;
const USAGE_FIELDS: &[&str] = &[
    "input",
    "output",
    "cacheRead",
    "cacheWrite",
    "cache_read",
    "cache_write",
    "reasoning",
    "totalTokens",
    "total_tokens",
];

#[derive(Deserialize, Serialize)]
struct Manifest {
    #[serde(rename = "sessionId")]
    id: String,
}

#[derive(Deserialize, Serialize)]
struct Envelope {
    message_id: String,
    turn_id: String,
    message: Message,
}

#[derive(Deserialize, Serialize)]
struct Message {
    role: String,
    model: Option<String>,
    provider: Option<String>,
    timestamp: Option<Value>,
    usage: Map<String, Value>,
}

fn entries(path: &Path, budget: &mut usize, cancelled: &impl Fn() -> bool) -> Vec<PathBuf> {
    if cancelled() {
        return Vec::new();
    }
    let mut paths: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .take(*budget)
        .take_while(|_| !cancelled())
        .inspect(|_| *budget -= 1)
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(component))
        .map(|entry| entry.path())
        .collect();
    paths.sort_unstable();
    paths
}

pub(super) fn profiles(home: &Path, cancelled: &impl Fn() -> bool) -> Vec<PathBuf> {
    let mut budget = MAX_HOME_ENTRIES;
    [home.join(".minimax"), home.join(".mavis")]
        .into_iter()
        .chain(
            entries(home, &mut budget, cancelled)
                .into_iter()
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            !matches!(name, ".minimax" | ".mavis") && minimax_profile(name)
                        })
                }),
        )
        .map(|profile| profile.join(SESSION_PATH))
        .take_while(|_| !cancelled())
        .filter(|path| safe_ancestors(path))
        .collect()
}

fn bounded_read(
    path: &Path,
    file_limit: u64,
    budget: &mut u64,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<u8>> {
    let limit = file_limit.min(*budget);
    if cancelled() || limit == 0 || !path.parent().is_some_and(safe_ancestors) {
        return None;
    }
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || !ordinary(&metadata) || metadata.len() > limit {
        return None;
    }
    let mut input = File::open(path).ok()?.take(limit + 1);
    let mut bytes = Vec::new();
    let mut buffer = [0; 32 * 1024];
    while !cancelled() {
        let read = input.read(&mut buffer).ok()?;
        if read == 0 {
            return (bytes.len() as u64 <= limit).then_some(bytes);
        }
        *budget = budget.saturating_sub(read as u64);
        bytes.extend_from_slice(&buffer[..read]);
    }
    None
}

fn copy_usage(
    out: &mut BufWriter<File>,
    bytes: &[u8],
    cancelled: &impl Fn() -> bool,
) -> std::io::Result<()> {
    for line in bytes.split(|byte| *byte == b'\n') {
        if cancelled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let line = String::from_utf8_lossy(line);
        if !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(mut row) = serde_json::from_str::<Envelope>(line.trim_start_matches('\u{feff}'))
        else {
            continue;
        };
        if row.message.role != "assistant" {
            continue;
        }
        let scalar = |value: &Value| {
            value.is_number()
                || value
                    .as_str()
                    .is_some_and(|text| text.trim().parse::<f64>().is_ok_and(f64::is_finite))
        };
        row.message.usage.retain(|key, value| {
            if key == "cache"
                && let Some(cache) = value.as_object_mut()
            {
                cache
                    .retain(|key, value| matches!(key.as_str(), "read" | "write") && scalar(value));
                return !cache.is_empty();
            }
            USAGE_FIELDS.contains(&key.as_str()) && scalar(value)
        });
        row.message.timestamp = row.message.timestamp.filter(scalar);
        if row.message.usage.is_empty() || row.message.timestamp.is_none() {
            continue;
        }
        serde_json::to_writer(&mut *out, &row)?;
        out.write_all(b"\n")?;
    }
    Ok(())
}

fn sessions(
    root: &Path,
    depth: usize,
    budget: &mut usize,
    found: &mut Vec<PathBuf>,
    cancelled: &impl Fn() -> bool,
) {
    if cancelled() {
        return;
    }
    if depth == 0 {
        found.push(root.to_owned());
        return;
    }
    for next in entries(root, budget, cancelled)
        .into_iter()
        .take_while(|_| !cancelled())
        .filter(|path| safe_dir(path))
    {
        sessions(&next, depth - 1, budget, found, cancelled);
    }
}

pub(in crate::usage) struct Projection {
    folder: TempDir,
    stamp: u64,
}

impl Projection {
    pub(in crate::usage) fn path(&self) -> &Path {
        self.folder.path()
    }
}

/// Changes when a session file is added, removed, resized or written.
fn stamp(sessions: &[PathBuf], cancelled: &impl Fn() -> bool) -> u64 {
    let mut hash = DefaultHasher::new();
    for session in sessions {
        let mut budget = MAX_SNAPSHOT_ENTRIES + 1;
        let snapshots = session.join("snapshots");
        let snapshots = safe_dir(&snapshots).then(|| entries(&snapshots, &mut budget, cancelled));
        for path in ["manifest.json", "messages.jsonl"]
            .map(|name| session.join(name))
            .into_iter()
            .chain(snapshots.into_iter().flatten())
        {
            let state = fs::symlink_metadata(&path)
                .ok()
                .map(|meta| (meta.len(), meta.modified().ok()));
            (path, state).hash(&mut hash);
        }
    }
    hash.finish()
}

/// Removes the folders and files `stage` creates, and keeps any folder holding others.
pub(super) fn clean(folder: &Path) {
    let day = folder.join(DAY_PATH);
    if safe_ancestors(&day) {
        for session in
            super::child_directories(fs::read_dir(&day).into_iter().flatten(), usize::MAX)
        {
            for name in ["manifest.json", "messages.jsonl"] {
                let _ = fs::remove_file(session.join(name));
            }
            let _ = fs::remove_dir(session);
        }
    }
    for path in day.ancestors().take_while(|path| path.starts_with(folder)) {
        if safe_dir(path) {
            let _ = fs::remove_dir(path);
        }
    }
}

pub(super) fn stage(
    cache: &Path,
    profiles: &[PathBuf],
    previous: Option<Arc<Projection>>,
    cancelled: &impl Fn() -> bool,
) -> Option<Arc<Projection>> {
    if profiles.is_empty() || cancelled() {
        return None;
    }
    let folder = cache.join(STAGING);
    fs::create_dir_all(&folder).ok()?;
    if !safe_ancestors(&folder) || folder.to_string_lossy().contains(',') {
        return None;
    }
    let mut directory_budget = MAX_STORE_ENTRIES;
    let mut byte_budget = MAX_SCAN_BYTES;
    let mut found = Vec::new();
    for profile in profiles {
        if cancelled() {
            return None;
        }
        if safe_ancestors(profile) {
            sessions(profile, 4, &mut directory_budget, &mut found, cancelled);
        }
    }
    let stamp = stamp(&found, cancelled);
    if cancelled() {
        return None;
    }
    if let Some(previous) = previous
        && previous.stamp == stamp
        && safe_dir(&previous.path().join(SESSION_PATH))
    {
        return Some(previous);
    }
    let stage = tempfile::Builder::new()
        .prefix(&format!("{PREFIX}{}-", std::process::id()))
        .tempdir_in(folder)
        .ok()?;
    for (index, session) in found.into_iter().enumerate() {
        if cancelled() {
            return None;
        }
        let Some(manifest) = bounded_read(
            &session.join("manifest.json"),
            MAX_MANIFEST_BYTES,
            &mut byte_budget,
            cancelled,
        )
        .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
        .filter(|manifest| !manifest.id.trim().is_empty()) else {
            continue;
        };
        let snapshots = session.join("snapshots");
        let mut snapshot_budget = MAX_SNAPSHOT_ENTRIES + 1;
        let snapshots =
            safe_dir(&snapshots).then(|| entries(&snapshots, &mut snapshot_budget, cancelled));
        if snapshot_budget == 0 {
            continue;
        }
        let output = stage.path().join(DAY_PATH).join(format!("{index:05}"));
        fs::create_dir_all(&output).ok()?;
        fs::write(
            output.join("manifest.json"),
            serde_json::to_vec(&manifest).ok()?,
        )
        .ok()?;
        let mut out = BufWriter::new(File::create(output.join("messages.jsonl")).ok()?);
        let snapshots = snapshots.into_iter().flatten().filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        });
        // Keep the scanner's snapshot-before-active order and message IDs for deduplication.
        for path in snapshots.chain([session.join("messages.jsonl")]) {
            if cancelled() {
                return None;
            }
            if let Some(bytes) = bounded_read(&path, MAX_FILE_BYTES, &mut byte_budget, cancelled) {
                copy_usage(&mut out, &bytes, cancelled).ok()?;
            }
        }
        out.flush().ok()?;
    }
    (safe_dir(&stage.path().join(SESSION_PATH)) && !cancelled()).then(|| {
        Arc::new(Projection {
            folder: stage,
            stamp,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn files_at_the_minimax_wsl_cap_are_read_and_larger_files_are_skipped() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("messages.jsonl");
        let file = File::create(&path).unwrap();
        file.set_len(MAX_FILE_BYTES).unwrap();
        let mut budget = MAX_FILE_BYTES * 2;
        let kept = bounded_read(&path, MAX_FILE_BYTES, &mut budget, &|| false).unwrap();
        assert_eq!(kept.len() as u64, MAX_FILE_BYTES);
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert!(bounded_read(&path, MAX_FILE_BYTES, &mut budget, &|| false).is_none());
        assert_eq!(budget, MAX_FILE_BYTES);
    }

    #[test]
    fn named_profile_keeps_ordered_usage_without_copying_transcripts_or_databases() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let profile = home.join(".mavis-fixture");
        let session = profile.join(SESSION_PATH).join("2026/12/14/fixture");
        fs::create_dir_all(session.join("snapshots")).unwrap();
        fs::create_dir_all(profile.join("v2/sqlite")).unwrap();
        fs::write(
            profile.join("v2/sqlite/runtime-state.sqlite"),
            "fixture database",
        )
        .unwrap();
        fs::write(profile.join("outside.jsonl"), "not part of the store").unwrap();
        fs::write(
            session.join("manifest.json"),
            br#"{"sessionId":"mvs_fixture","title":"fixture private title"}"#,
        )
        .unwrap();
        let row = |id, role, input| {
            json!({
                "message_id": id, "turn_id": "fixture:turn",
                "message": {
                    "role": role, "model": "MiniMax-M2.5", "provider": "minimax",
                    "timestamp": "1797264000000",
                    "usage": {"input": input, "output": 12, "reasoning": 3,
                              "cache": {"read": "6", "write": 2, "extra": "fixture secret"},
                              "totalTokens": 63, "metadata": {"text": "fixture secret"}},
                    "content": "fixture private content"
                }
            })
        };
        fs::write(
            session.join("snapshots/001.jsonl"),
            row("first", "assistant", 40).to_string(),
        )
        .unwrap();
        fs::write(
            session.join("messages.jsonl"),
            [row("first", "assistant", 40), row("user", "user", 1_000)]
                .map(|row| row.to_string())
                .join("\n"),
        )
        .unwrap();
        let overflow = session.with_file_name("early-overflow");
        let overflow_snapshots = overflow.join("snapshots");
        fs::create_dir_all(&overflow_snapshots).unwrap();
        fs::write(
            overflow.join("manifest.json"),
            br#"{"sessionId":"mvs_overflow"}"#,
        )
        .unwrap();
        for index in 0..=MAX_SNAPSHOT_ENTRIES {
            File::create(overflow_snapshots.join(format!("{index:04}.jsonl"))).unwrap();
        }
        let discovered = profiles(&home, &|| false);
        assert_eq!(discovered, [profile.join(SESSION_PATH)]);
        let cache = root.path().join("cache");
        let projection = stage(&cache, &discovered, None, &|| false).unwrap();
        let again = |previous| stage(&cache, &discovered, previous, &|| false).unwrap();
        let reused = again(Some(projection.clone()));
        assert!(Arc::ptr_eq(&projection, &reused));
        drop(reused);
        fs::write(session.join("snapshots/002.jsonl"), "").unwrap();
        let changed = again(Some(projection.clone()));
        assert!(!Arc::ptr_eq(&projection, &changed));
        drop(changed);
        let staged = projection
            .path()
            .join(SESSION_PATH)
            .join("0000/00/00/00001");
        assert!(!projection.path().join("v2/sqlite").exists());
        assert!(!projection.path().join("outside.jsonl").exists());
        assert!(!staged.with_file_name("00000").exists());
        assert!(
            !fs::read_to_string(staged.join("manifest.json"))
                .unwrap()
                .contains("private")
        );
        let text = fs::read_to_string(staged.join("messages.jsonl")).unwrap();
        assert!(
            !text.contains("private") && !text.contains("secret") && !text.contains("\"user\"")
        );
        let rows: Vec<Envelope> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.message_id == "first" && row.turn_id == "fixture:turn")
        );
        assert_eq!(
            rows[0].message.usage["cache"],
            json!({"read":"6","write":2})
        );
        assert_eq!(rows[0].message.usage["totalTokens"], 63);
        if let Some(scanner) = std::env::var_os("TOKEN_MONITOR_TEST_MINIMAX_SCANNER") {
            let home = root.path().join("native-home");
            fs::create_dir(&home).unwrap();
            let result = std::process::Command::new(scanner)
                .env_clear()
                .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("APPDATA", &home)
                .env("LOCALAPPDATA", &home)
                .env("TOKSCALE_CONFIG_DIR", root.path().join("scanner"))
                .env("TOKSCALE_PRICING_CACHE_ONLY", "1")
                .env(
                    "TOKSCALE_EXTRA_DIRS",
                    format!("mcode:{}", projection.path().display()),
                )
                .args([
                    "--offline",
                    "--json",
                    "--no-spinner",
                    "--client",
                    "mcode",
                    "--group-by",
                    "client,model",
                    "--since",
                    "2026-12-14",
                    "--until",
                    "2026-12-16",
                ])
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let report: Value = serde_json::from_slice(&result.stdout).unwrap();
            let entries = report["entries"].as_array().unwrap();
            assert_eq!(entries.len(), 1, "{entries:?}");
            assert_eq!(entries[0]["client"], "mcode");
            for (field, count) in [
                ("input", 40),
                ("output", 12),
                ("cacheRead", 6),
                ("cacheWrite", 2),
                ("reasoning", 3),
            ] {
                assert_eq!(entries[0][field], count, "{field}");
            }
        }
        let output = projection.path().to_owned();
        drop(projection);
        assert!(!output.exists());
        assert!(stage(&cache, &discovered, None, &|| true).is_none());
    }
}
