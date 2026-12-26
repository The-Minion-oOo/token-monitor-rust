use super::{
    Backing, Operation, Room, Sources, Transcript, Turn, TurnParser, Turns, clean_title,
    finish_turns, for_reader, image_marker, model_name, open_local, ordinary, preview, read_error,
};
use crate::session_activity::Context;
use crate::usage::wsl::RunningDistributions;
use crate::usage::{Config, Tool, dsh_sessions};
use chrono::DateTime;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

fn log_rank(name: &str) -> Option<u64> {
    let name = name
        .strip_suffix(".zstd")
        .unwrap_or(name)
        .strip_suffix(".jsonl")?;
    if name == "session" {
        Some(0)
    } else {
        let version = name.strip_prefix("session.v")?;
        version
            .bytes()
            .all(|digit| digit.is_ascii_digit())
            .then(|| version.parse().ok())
            .flatten()
    }
}

/// The first bytes of a zstd file.
pub(super) const ZSTD: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

/// A small compressed log can expand to any size.
pub(super) const EXPANDED_LIMIT: u64 = 512 * 1024 * 1024;

struct Expanded<R>(io::Take<R>);

impl<R: Read> Read for Expanded<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.0.limit() == 0 && !buffer.is_empty() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.read(buffer)
    }
}

pub(super) fn reader(file: File) -> io::Result<Box<dyn Read>> {
    let mut file = BufReader::new(file);
    if file.fill_buf()?.starts_with(&ZSTD) {
        let mut decoder = zstd::stream::read::Decoder::with_buffer(file)?;
        decoder.window_log_max(27)?;
        Ok(Box::new(Expanded(decoder.take(EXPANDED_LIMIT))))
    } else {
        Ok(Box::new(file))
    }
}

fn header_id(path: &Path) -> Option<String> {
    let mut line = Vec::new();
    BufReader::new(reader(open_local(path).ok()?).ok()?.take(64 * 1024))
        .read_until(b'\n', &mut line)
        .ok()?;
    let header: Value = parse_line(&line)?;
    (header["type"] == "session")
        .then(|| header["id"].as_str().map(str::to_owned))
        .flatten()
}

/// How full the context window was at the last request, and whether the last turn is over.
#[derive(Default)]
pub(super) struct Progress {
    window: u64,
    tokens: u64,
    pub(super) ended: Option<bool>,
}

impl Progress {
    pub(super) fn context(&self) -> Option<Context> {
        Context::new(self.tokens, self.window)
    }

    pub(super) fn observe(&mut self, line: &[u8]) {
        // The other lines are long, and there are many.
        let mut words = line.split(|&byte| byte == b'"');
        let telling: [&[u8]; 4] = [b"turn/start", b"turn/end", b"request/context", b"usage"];
        if !words.any(|word| telling.contains(&word)) {
            return;
        }
        let Some(event) = parse_line(line) else {
            return;
        };
        let data = &event["data"];
        match event["type"].as_str() {
            Some("turn/start") => self.ended = Some(false),
            Some("turn/end") => self.ended = Some(true),
            Some("request/context") => {
                // The model changed, so the old size says nothing about the new window.
                self.window = data["contextWindow"].as_u64().unwrap_or(0);
                self.tokens = 0;
            }
            _ if data["chunk"]["type"] == "usage" => {
                let usage = &data["chunk"]["usage"];
                let counts = ["inputTokens", "outputTokens"];
                let tokens = counts.map(|name| usage[name].as_u64().unwrap_or(0));
                let tokens = tokens[0].saturating_add(tokens[1]);
                if tokens > 0 {
                    self.tokens = tokens;
                }
            }
            _ => {}
        }
    }
}

fn parse_line(line: &[u8]) -> Option<Value> {
    serde_json::from_slice(line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)).ok()
}

/// The folders in a session folder, and its newest log.
fn session_log(folder: &Path) -> (Vec<PathBuf>, Option<(PathBuf, fs::Metadata)>) {
    let mut folders = Vec::new();
    let mut preferred: Option<(u64, PathBuf, fs::Metadata)> = None;
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !ordinary(&meta) {
            continue;
        }
        let path = entry.path();
        if meta.is_dir() {
            folders.push(path);
        } else if meta.is_file()
            && let Some(rank) = entry.file_name().to_str().and_then(log_rank)
            && preferred.as_ref().is_none_or(|(best, existing, _)| {
                rank > *best || (rank == *best && path < *existing)
            })
        {
            preferred = Some((rank, path, meta));
        }
    }
    (folders, preferred.map(|(_, path, meta)| (path, meta)))
}

/// Finds the log of each session, first in the folder where it was found before.
pub(super) fn add_sources(
    config: &Config,
    sources: &mut Sources,
    known: &mut BTreeMap<String, PathBuf>,
    running: &RunningDistributions,
    cancelled: &impl Fn() -> bool,
) {
    let mut wanted: BTreeSet<_> = sources
        .iter()
        .filter(|((tool, _), source)| *tool == Tool::Dsh && source.transcript.is_none())
        .map(|((_, id), _)| id.clone())
        .collect();
    if wanted.is_empty() {
        return;
    }
    let root = dsh_sessions(&config.scanner_home);
    if !running.reaches(&root)
        || !fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_dir() && ordinary(&meta))
    {
        return;
    }
    let Ok(root) = root.canonicalize() else {
        return;
    };
    let mut folders = vec![root.clone()];
    folders.extend(wanted.iter().filter_map(|id| known.get(id).cloned()));
    while !wanted.is_empty()
        && let Some(folder) = folders.pop()
    {
        if cancelled() {
            return;
        }
        let (inner, log) = session_log(&folder);
        folders.extend(inner);
        let Some((path, meta)) = log else { continue };
        let Some(id) = header_id(&path).or_else(|| folder.file_name()?.to_str().map(str::to_owned))
        else {
            continue;
        };
        if wanted.remove(&id)
            && let Some(source) = sources.get_mut(&(Tool::Dsh, id.clone()))
        {
            known.insert(id, folder);
            source.transcript = Some(Transcript {
                tool: Tool::Dsh,
                path,
                root: root.clone(),
                modified: meta.modified().ok(),
                len: meta.len(),
                backing: Backing::Dsh,
            });
        }
    }
}

enum Entry {
    Prompt(String),
    Usage { turn: Turn, identity: String },
}

fn prompt(content: &Value) -> Option<String> {
    let content = content.as_array()?;
    let images = content
        .iter()
        .filter(|block| block["type"] == "image")
        .count();
    let marker = image_marker(images);
    let texts = content.iter().filter(|block| block["type"] == "text");
    let texts = texts.filter_map(|block| block["text"].as_str());
    preview(marker.as_deref().into_iter().chain(texts))
}

fn entry(record: &Value, session_id: &str) -> Option<Entry> {
    let time = DateTime::from_timestamp_millis(record["time"].as_i64()?.max(0))?;
    if time.timestamp_millis() == 0 {
        return None;
    }
    let data = &record["data"];
    let operation = match record["type"].as_str()? {
        "user/message" if data["source"]["kind"] == "user" => {
            return prompt(&data["content"]).map(Entry::Prompt);
        }
        "assistant/message" => None,
        "assistant/attempt" => Some(Operation::AssistantAttempt),
        "compaction/summary" => Some(Operation::CompactionSummary),
        _ => return None,
    };
    let direct = &data["usage"];
    let usage = if operation != Some(Operation::AssistantAttempt) && direct.is_object() {
        direct
    } else if operation == Some(Operation::CompactionSummary) {
        return None;
    } else {
        data["stream"].as_array()?.iter().rev().find_map(|chunk| {
            let usage = &chunk["chunk"]["usage"];
            (chunk["type"] == "chunk" && chunk["chunk"]["type"] == "usage" && usage.is_object())
                .then_some(usage)
        })?
    };
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let output = count("outputTokens");
    let reasoning = count("reasoningTokens").min(output);
    // Keep the inclusive output shown by the original Session Detail view.
    let source = &data["message"]["source"];
    let served = &source["replayState"]["response"]["responseModel"];
    let model = served
        .as_str()
        .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("keepalive"))
        .map(|_| served)
        .unwrap_or(&source["model"]);
    let mut turn = Turn {
        time: Some(time),
        model: model_name(model),
        input: count("inputTokens"),
        output,
        cache_read: count("cacheReadTokens"),
        cache_write: count("cacheWriteTokens"),
        reasoning,
        operation,
        ..Turn::default()
    };
    if turn.total() == 0 {
        return None;
    }
    if operation != Some(Operation::CompactionSummary) {
        for block in data["message"]["content"].as_array().into_iter().flatten() {
            if block["type"] == "tool-call" {
                super::add_tool(
                    &mut turn.tools,
                    block["name"].as_str().and_then(clean_title),
                );
            }
        }
    }
    let text_id = |value: &Value, prefix: &str| {
        value
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| format!("{prefix}:{id}"))
    };
    let sequence = || record["seq"].as_i64().map(|seq| format!("seq:{seq}"));
    let key = if operation == Some(Operation::AssistantAttempt) {
        text_id(&data["attemptId"], "attempt")
            .or_else(|| text_id(&data["retryId"], "attempt"))
            .or_else(sequence)
            .or_else(|| {
                Some(format!(
                    "turn:{}:step:{}",
                    data["turn"].as_i64()?,
                    data["step"].as_i64()?
                ))
            })
    } else {
        text_id(&data["message"]["id"], "message")
            .or_else(|| {
                (operation == Some(Operation::CompactionSummary))
                    .then(|| text_id(&data["compactionId"], "summary"))
                    .flatten()
            })
            .or_else(sequence)
    }
    .unwrap_or_else(|| format!("session:{session_id}"));
    let identity = format!(
        "{operation:?}:{key}:{}:{}:{}:{}:{}:{}:{}:{}",
        time.timestamp_millis(),
        source["provider"].as_str().unwrap_or_default(),
        model.as_str().unwrap_or_default(),
        turn.input,
        turn.output,
        turn.cache_read,
        turn.cache_write,
        turn.reasoning,
    );
    Some(Entry::Usage { turn, identity })
}

pub(super) fn read_turns(
    source: &Transcript,
    cancelled: impl Fn() -> bool,
) -> Result<Turns, &'static str> {
    let file = source
        .open()
        .and_then(reader)
        .map_err(|_| "DeepSeek Harness transcript is unavailable.")?;
    let room = Room::new();
    let mut entries = Vec::new();
    let mut session_id = None;
    let mut legacy_cut = None;
    let mut tagged_cut = None;
    let mut seeded = false;
    let mut valid = true;
    let scan = for_reader(
        file,
        0,
        || cancelled() || room.is_full(0),
        |line| {
            if room.is_full(entries.len() / 2) {
                return false;
            }
            let Some(record) = parse_line(line) else {
                valid &= line.iter().all(u8::is_ascii_whitespace);
                return true;
            };
            if record["type"] == "session" && session_id.is_none() {
                session_id = Some(record["id"].as_str().unwrap_or_default().to_owned());
                legacy_cut = record["seedLength"].as_i64();
                seeded = record["isSeeded"] == true;
            } else if record["type"] == "session/end-seed"
                && record["data"]["inherited"] == true
                && let Some(seq) = record["seq"].as_i64()
            {
                tagged_cut = Some(seq);
            } else if let Some(entry) = entry(&record, session_id.as_deref().unwrap_or_default()) {
                entries.push((session_id.is_some(), record["seq"].as_i64(), entry));
            }
            true
        },
    );
    let complete = match scan {
        Ok(scan) => scan.complete && valid,
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof && !entries.is_empty() => false,
        Err(error) => {
            return Err(read_error(
                &error,
                "Could not read the DeepSeek Harness transcript.",
            ));
        }
    };
    room.check()?;
    let cut = legacy_cut.or(seeded.then_some(tagged_cut).flatten());
    let mut seen = BTreeSet::new();
    let mut parser = TurnParser::default();
    let mut rows = Vec::new();
    for (after_header, seq, entry) in entries {
        if after_header
            && ((seeded && cut.is_none()) || seq.zip(cut).is_some_and(|(seq, cut)| seq < cut))
        {
            continue;
        }
        match entry {
            Entry::Prompt(title) => parser.next_prompt = Some(title),
            Entry::Usage { turn, identity } => {
                if seen.insert(identity) {
                    parser.push_reply(turn, &mut rows);
                }
            }
        }
    }
    Ok(finish_turns(rows, parser.prompts, complete, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn retains_complete_replies_before_an_incomplete_zstd_frame() -> io::Result<()> {
        let first = concat!(
            "{\"type\":\"session\",\"id\":\"saved\"}\n",
            "{\"type\":\"assistant/message\",\"seq\":1,\"time\":1000,",
            "\"data\":{\"usage\":{\"inputTokens\":10,\"outputTokens\":5}}}\n",
        );
        let second = concat!(
            "{\"type\":\"assistant/message\",\"seq\":2,\"time\":2000,",
            "\"data\":{\"usage\":{\"inputTokens\":20,\"outputTokens\":6}}}\n",
        );
        let mut bytes = zstd::stream::encode_all(first.as_bytes(), 1)?;
        let torn = zstd::stream::encode_all(second.as_bytes(), 1)?;
        bytes.extend_from_slice(&torn[..torn.len() - 8]);

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("token-monitor-dsh-{}-{nonce}", std::process::id()));
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let path = root.join("session.v4.jsonl.zstd");
        fs::write(&path, &bytes)?;
        let source = Transcript {
            tool: Tool::Dsh,
            path: path.clone(),
            root: root.clone(),
            modified: None,
            len: bytes.len() as u64,
            backing: Backing::Dsh,
        };
        let result = read_turns(&source, || false);
        fs::remove_file(path)?;
        fs::remove_dir(root)?;
        let turns = result.map_err(io::Error::other)?;
        assert_eq!(
            (turns.total, turns.rows.len(), turns.complete),
            (15, 1, false)
        );
        Ok(())
    }
}
