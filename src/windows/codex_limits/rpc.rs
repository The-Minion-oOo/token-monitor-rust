use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(15);
const OUTPUT_LIMIT: u64 = 256 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Window {
    pub bucket: Option<String>,
    pub minutes: u32,
    pub used: f64,
    pub reset: Option<DateTime<Utc>>,
}

pub(super) struct Snapshot {
    pub checked: DateTime<Utc>,
    pub windows: Vec<Window>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Error {
    Missing,
    Start,
    Unavailable,
    TimedOut,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reading {
    #[serde(alias = "rate_limits")]
    rate_limits: Option<Bucket>,
    #[serde(alias = "rate_limits_by_limit_id")]
    rate_limits_by_limit_id: Option<std::collections::BTreeMap<String, Bucket>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bucket {
    #[serde(alias = "limit_id")]
    limit_id: Option<String>,
    #[serde(alias = "limit_name")]
    limit_name: Option<String>,
    primary: Option<Value>,
    secondary: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rate {
    #[serde(alias = "used_percent")]
    used_percent: f64,
    #[serde(alias = "window_duration_mins", alias = "window_minutes")]
    window_duration_mins: u32,
    #[serde(alias = "resets_at")]
    resets_at: Option<Value>,
}

fn parse(value: Value) -> Result<Vec<Window>, Error> {
    let reading: Reading = serde_json::from_value(value).map_err(|_| Error::Unavailable)?;
    if reading.rate_limits.is_none() && reading.rate_limits_by_limit_id.is_none() {
        return Err(Error::Unavailable);
    }
    let mut by_id = reading.rate_limits_by_limit_id.unwrap_or_default();
    let direct = reading.rate_limits.and_then(|bucket| {
        if let Some(id) = bucket.limit_id.as_ref().filter(|id| id.as_str() != "codex") {
            by_id.entry(id.clone()).or_insert(bucket);
            None
        } else {
            Some(bucket)
        }
    });
    let canonical = by_id.remove("codex").or(direct);
    let named = by_id.into_iter().filter_map(|(id, bucket)| {
        let label: String = bucket
            .limit_name
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(id.trim())
            .chars()
            .filter(|ch| !ch.is_control())
            .take(64)
            .collect();
        (!label.is_empty()).then_some((Some(label), bucket))
    });
    let windows = canonical
        .into_iter()
        .map(|bucket| (None, bucket))
        .chain(named)
        .flat_map(|(bucket, limits)| {
            [limits.primary, limits.secondary]
                .into_iter()
                .flatten()
                .filter_map(move |rate| {
                    let rate: Rate = serde_json::from_value(rate).ok()?;
                    if !(0.0..=100.0).contains(&rate.used_percent) || rate.window_duration_mins == 0
                    {
                        return None;
                    }
                    let reset = rate.resets_at.and_then(|value| {
                        value
                            .as_i64()
                            .and_then(|stamp| DateTime::from_timestamp(stamp, 0))
                            .or_else(|| value.as_str()?.parse::<DateTime<Utc>>().ok())
                    });
                    Some(Window {
                        bucket: bucket.clone(),
                        minutes: rate.window_duration_mins,
                        used: rate.used_percent,
                        reset,
                    })
                })
        })
        .take(24)
        .collect();
    Ok(windows)
}

fn executable() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let (package, target) = if cfg!(target_arch = "aarch64") {
        ("codex-win32-arm64", "aarch64-pc-windows-msvc")
    } else {
        ("codex-win32-x64", "x86_64-pc-windows-msvc")
    };
    env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            let native = dir.join("codex.exe");
            let npm = dir
                .join("node_modules/@openai/codex/node_modules/@openai")
                .join(package)
                .join("vendor")
                .join(target)
                .join("bin/codex.exe");
            [native, npm]
        })
        .chain(
            env::var_os("LOCALAPPDATA")
                .map(|dir| PathBuf::from(dir).join("OpenAI/Codex/bin/codex.exe")),
        )
        .find(|path| path.is_absolute() && path.is_file())
}

pub(super) fn read(home: &Path, cancelled: &AtomicBool) -> Result<Snapshot, Error> {
    let exe = executable().ok_or(Error::Missing)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let mut child = Command::new(exe)
        .args([
            "-s",
            "read-only",
            "-a",
            "never",
            "app-server",
            "--listen",
            "stdio://",
        ])
        .env("CODEX_HOME", home)
        .env_remove(crate::hub::SECRET_ENV)
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::Start)?;
    let (input, output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let snapshot = exchange(input, output).map(|windows| Snapshot {
            checked: Utc::now(),
            windows,
        });
        let _ = tx.send(snapshot);
    });
    let started = Instant::now();
    let result = loop {
        if cancelled.load(Ordering::Relaxed) {
            break Err(Error::Unavailable);
        }
        if started.elapsed() >= TIMEOUT {
            break Err(Error::TimedOut);
        }
        match rx.recv_timeout(Duration::from_millis(75)) {
            Ok(result) => break result,
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err(Error::Unavailable),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn exchange(mut input: impl Write, output: impl Read) -> Result<Vec<Window>, Error> {
    let mut output = BufReader::new(output.take(OUTPUT_LIMIT));
    send(
        &mut input,
        json!({
            "id": 1, "method": "initialize",
            "params": {"clientInfo": {
                "name": "token_monitor_rust", "title": "Token Monitor Rust",
                "version": env!("CARGO_PKG_VERSION")
            }}
        }),
    )?;
    response(&mut output, 1)?;
    send(&mut input, json!({"method": "initialized"}))?;
    send(
        &mut input,
        json!({"id": 2, "method": "account/rateLimits/read"}),
    )?;
    parse(response(&mut output, 2)?)
}

fn send(input: &mut impl Write, message: Value) -> Result<(), Error> {
    serde_json::to_writer(&mut *input, &message).map_err(|_| Error::Unavailable)?;
    input
        .write_all(b"\n")
        .and_then(|()| input.flush())
        .map_err(|_| Error::Unavailable)
}

fn response(output: &mut impl BufRead, id: u64) -> Result<Value, Error> {
    let mut line = String::new();
    loop {
        line.clear();
        if output
            .read_line(&mut line)
            .map_err(|_| Error::Unavailable)?
            == 0
        {
            return Err(Error::Unavailable);
        }
        let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message.get("id").and_then(Value::as_u64) == Some(id) {
            if message.get("error").is_some() {
                return Err(Error::Unavailable);
            }
            return message
                .as_object_mut()
                .and_then(|object| object.remove("result"))
                .ok_or(Error::Unavailable);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_bucket_wins_and_named_windows_keep_their_labels() {
        let windows = parse(json!({
            "rateLimits": {"primary": {"usedPercent": 99, "windowDurationMins": 300}},
            "rateLimitsByLimitId": {
                "codex": {"secondary": {"usedPercent": 20.5, "windowDurationMins": 10080, "resetsAt": 1800000000}},
                "other": {"limitName": "Other model", "primary": {"usedPercent": 100, "windowDurationMins": 300}}
            }
        })).unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].minutes, 10080);
        assert_eq!(windows[0].used, 20.5);
        assert_eq!(windows[0].reset.unwrap().timestamp(), 1800000000);
        assert_eq!(windows[1].bucket.as_deref(), Some("Other model"));
        assert_eq!(windows[1].used, 100.0);
        assert_eq!(windows[1].reset, None);
    }

    #[test]
    fn successful_empty_differs_from_rpc_error_and_bad_envelope() {
        let mut sent = Vec::new();
        let output = b"{\"id\":1,\"result\":{}}\n{\"method\":\"notice\"}\n{\"id\":2,\"result\":{\"rateLimits\":{}}}\n";
        assert!(exchange(&mut sent, output.as_slice()).unwrap().is_empty());
        let methods: Vec<_> = sent
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice::<Value>(line).unwrap())
            .map(|message| message["method"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            methods,
            ["initialize", "initialized", "account/rateLimits/read"]
        );
        let error = b"{\"id\":1,\"result\":{}}\n{\"id\":2,\"error\":{}}\n";
        assert!(exchange(Vec::new(), error.as_slice()).is_err());
        assert!(parse(json!({"unrelated": true})).is_err());
    }
}
