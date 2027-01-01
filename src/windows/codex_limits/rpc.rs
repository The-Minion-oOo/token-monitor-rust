use super::history::Account;
use crate::hub;
use crate::platform::{child_job, in_background};
use crate::windows::{limit_readings::plausible, proxy, shared_limits::reset_ends};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(15);
const OUTPUT_LIMIT: u64 = 256 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Window {
    pub bucket: Option<String>,
    pub minutes: u32,
    pub used: f64,
    pub reset: Option<DateTime<Utc>>,
}

pub(super) struct Snapshot {
    pub checked: DateTime<Utc>,
    pub windows: Vec<Window>,
    pub account: Option<Account>,
    pub plan: Option<String>,
    pub credits: Option<Credits>,
    pub reset_credits: Option<NonZeroU64>,
    /// When these expire, the first one first.
    pub reset_ends: Vec<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Credits {
    Balance(f64),
    Unlimited,
}

fn normalize_credits(value: &Value) -> Option<Credits> {
    if value.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return Some(Credits::Unlimited);
    }
    let balance = value.get("balance")?;
    let balance = balance
        .as_f64()
        .or_else(|| balance.as_str()?.trim().parse().ok())?;
    let has_credits = ["hasCredits", "has_credits"]
        .into_iter()
        .any(|key| value.get(key).and_then(Value::as_bool) == Some(true));
    (balance.is_finite() && balance >= 0.0 && (balance > 0.0 || has_credits))
        .then_some(Credits::Balance(if balance == 0.0 { 0.0 } else { balance }))
}

fn credits(value: &Value) -> Option<Credits> {
    let direct = value.get("rateLimits").or_else(|| value.get("rate_limits"));
    let buckets = value
        .get("rateLimitsByLimitId")
        .or_else(|| value.get("rate_limits_by_limit_id"))
        .and_then(Value::as_object);
    let main = buckets.and_then(|buckets| buckets.get("codex"));
    let direct_quota = direct.filter(|bucket| {
        ["primary", "secondary"]
            .into_iter()
            .any(|key| bucket.get(key).is_some_and(Value::is_object))
    });
    if let Some(value) = main
        .or(direct_quota)
        .and_then(|bucket| bucket.get("credits"))
        .or_else(|| value.get("credits"))
        .or_else(|| direct.and_then(|bucket| bucket.get("credits")))
    {
        return normalize_credits(value);
    }
    if main.is_some() || direct_quota.is_some() {
        return None;
    }
    let mut legacy = buckets?
        .values()
        .map(|bucket| normalize_credits(bucket.get("credits")?));
    let first = legacy.next().flatten()?;
    legacy
        .all(|reading| reading == Some(first))
        .then_some(first)
}

/// The plan of the main Codex quota, as the service names it.
fn plan(value: &Value) -> Option<String> {
    let main = ["rateLimitsByLimitId", "rate_limits_by_limit_id"]
        .into_iter()
        .filter_map(|key| value.get(key)?.get("codex"));
    let direct = ["rateLimits", "rate_limits"]
        .into_iter()
        .filter_map(|key| value.get(key));
    main.chain(direct).find_map(plan_of)
}

/// The plan a quota or an account names.
fn plan_of(value: &Value) -> Option<String> {
    let plan = [value.get("planType"), value.get("plan_type")]
        .into_iter()
        .find_map(|plan| plan?.as_str())?
        .trim();
    let named = !plan.is_empty() && plan.len() <= 64 && !plan.chars().any(char::is_control);
    named.then(|| plan.to_owned())
}

fn reset_credits(value: &Value) -> Option<(NonZeroU64, Vec<DateTime<Utc>>)> {
    fn reading(value: &Value) -> Option<&Value> {
        ["rateLimitResetCredits", "rate_limit_reset_credits"]
            .into_iter()
            .filter_map(|key| value.get(key))
            .find(|value| !value.is_null())
    }
    let codex = value
        .get("rateLimitsByLimitId")
        .filter(|value| !value.is_null())
        .or_else(|| value.get("rate_limits_by_limit_id"))
        .and_then(|limits| limits.get("codex"));
    let direct = || {
        value
            .get("rateLimits")
            .filter(|value| !value.is_null())
            .or_else(|| value.get("rate_limits"))
    };
    let reading = reading(value).or_else(|| {
        codex
            .or_else(direct)
            .filter(|bucket| {
                ["limitId", "limit_id"]
                    .into_iter()
                    .filter_map(|key| bucket.get(key))
                    .filter(|id| !id.is_null())
                    .all(|id| id.as_str() == Some("codex"))
            })
            .and_then(reading)
    })?;
    let count = [
        "availableCount",
        "available_count",
        "available",
        "remainingCount",
        "remaining_count",
    ]
    .into_iter()
    .filter_map(|key| reading.get(key))
    .find(|value| !value.is_null())?;
    let count = count
        .as_f64()
        .or_else(|| count.as_str()?.trim().parse().ok())?;
    if !(1.0..=9_007_199_254_740_991.0).contains(&count) {
        return None;
    }
    let ends = hub::limits::reset_credits(reading);
    let ends = ends.map_or(Vec::new(), |resets| reset_ends(&resets));
    Some((NonZeroU64::new(count.floor() as u64)?, ends))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Error {
    Missing,
    Start,
    SignedOut,
    Unavailable,
    TimedOut,
    DifferentAccount,
    ProfileSettings,
    ProxyConfiguration,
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

fn window(value: &Value, bucket: Option<String>) -> Option<Window> {
    let rate = Rate::deserialize(value).ok()?;
    if rate.window_duration_mins == 0 {
        return None;
    }
    let reset = rate.resets_at.and_then(|value| {
        value
            .as_i64()
            .and_then(|stamp| DateTime::from_timestamp(stamp, 0))
            .or_else(|| value.as_str()?.parse::<DateTime<Utc>>().ok())
            .filter(plausible)
    });
    Some(Window {
        bucket,
        minutes: rate.window_duration_mins,
        used: rate.used_percent.clamp(0.0, 100.0),
        reset,
    })
}

fn parse(value: &Value) -> Result<Vec<Window>, Error> {
    let reading = Reading::deserialize(value).map_err(|_| Error::Unavailable)?;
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
                .filter_map(move |rate| window(&rate, bucket.clone()))
        })
        .take(24)
        .collect();
    Ok(windows)
}

#[cfg(unix)]
pub(super) fn executable() -> Option<PathBuf> {
    let bundled = PathBuf::from("/Applications/Codex.app/Contents/Resources/codex");
    crate::windows::tool_limits::cli::executable("codex")
        .or_else(|| bundled.is_file().then_some(bundled))
}

#[cfg(windows)]
pub(super) fn executable() -> Option<PathBuf> {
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

/// Lets Codex use only the sign-in in `home`.
pub(super) fn in_home<'a>(command: &'a mut Command, home: &Path) -> &'a mut Command {
    command
        .env("CODEX_HOME", home)
        .env_remove(hub::SECRET_ENV)
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .env_remove("CODEX_ACCESS_TOKEN")
}

pub(super) fn in_managed_home<'a>(command: &'a mut Command, home: &Path) -> &'a mut Command {
    in_home(command, home).args(["-c", "cli_auth_credentials_store=\"file\""])
}

pub(super) fn read(
    home: &Path,
    cancelled: &AtomicBool,
    route: Option<&proxy::Route>,
) -> Result<Snapshot, Error> {
    let exe = executable().ok_or(Error::Missing)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let mut command = Command::new(&exe);
    #[cfg(unix)]
    crate::windows::tool_limits::cli::add_folder(&mut command, &exe);
    in_home(&mut command, home)
        .args([
            "-s",
            "read-only",
            "-a",
            "never",
            "app-server",
            "--listen",
            "stdio://",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(route) = route {
        route.apply(&mut command);
    }
    let mut child = in_background(&mut command)
        .spawn()
        .map_err(|_| Error::Start)?;
    let job = child_job(&child);
    let (input, output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let snapshot = exchange(input, output);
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
    // The app server can start helpers of its own. They end with it.
    drop(job);
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn exchange(mut input: impl Write, output: impl Read) -> Result<Snapshot, Error> {
    let mut output = BufReader::new(output.take(OUTPUT_LIMIT));
    let mut account_changed = false;
    send(
        &mut input,
        json!({
            "id": 1, "method": "initialize",
            "params": {"capabilities": {"experimentalApi": true}, "clientInfo": {
                "name": "token_monitor_rust", "title": "Token Monitor Rust",
                "version": env!("CARGO_PKG_VERSION")
            }}
        }),
    )?;
    response(&mut output, 1, &mut account_changed)?;
    send(&mut input, json!({"method": "initialized"}))?;
    let before = read_account(&mut input, &mut output, 3, &mut account_changed)?;
    let named = before.as_ref().and_then(|value| plan_of(&value["account"]));
    let before = before.as_ref().and_then(account);
    account_changed = false;
    send(
        &mut input,
        json!({"id": 2, "method": "account/rateLimits/read"}),
    )?;
    let response = response(&mut output, 2, &mut account_changed)?;
    let credits = credits(&response);
    let windows = match parse(&response) {
        Ok(windows) => windows,
        Err(_) if credits.is_some() => Vec::new(),
        Err(error) => return Err(error),
    };
    let reset_credits = if windows.is_empty() && credits.is_none() {
        None
    } else {
        reset_credits(&response)
    };
    let (reset_credits, reset_ends) = reset_credits.unzip();
    let checked = Utc::now();
    let account = if before.is_some() && !account_changed {
        let after = match read_account(&mut input, &mut output, 4, &mut account_changed) {
            Err(Error::SignedOut) => return Err(Error::SignedOut),
            other => other.ok().flatten().as_ref().and_then(account),
        };
        before.filter(|before| !account_changed && Some(before) == after.as_ref())
    } else {
        None
    };
    Ok(Snapshot {
        checked,
        windows,
        account,
        // A quota can come without a plan, and then the account says which one it is.
        plan: plan(&response).or(named.filter(|_| !account_changed)),
        credits,
        reset_credits,
        reset_ends: reset_ends.unwrap_or_default(),
    })
}

fn read_account(
    input: &mut impl Write,
    output: &mut impl BufRead,
    id: u64,
    account_changed: &mut bool,
) -> Result<Option<Value>, Error> {
    send(
        input,
        json!({"id": id, "method": "account/read", "params": {"refreshToken": false}}),
    )?;
    let Some(value) = response(output, id, account_changed).ok() else {
        return Ok(None);
    };
    if value.get("account").is_some_and(Value::is_null)
        && value.get("requiresOpenaiAuth").and_then(Value::as_bool) == Some(true)
    {
        return Err(Error::SignedOut);
    }
    Ok(Some(value))
}

fn account(value: &Value) -> Option<Account> {
    if value.pointer("/account/type")?.as_str()? != "chatgpt" {
        return None;
    }
    let workspace_id = value
        .pointer("/workspaceRouting/chatgptAccountId")?
        .as_str()?;
    let clean = |pointer| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 254 && !s.chars().any(char::is_control))
    };
    let email = clean("/account/email");
    let mut account = match value.get("userId").and_then(Value::as_str) {
        Some(user) => Account::codex(user, workspace_id)?,
        None => Account::codex_email(email?, workspace_id)?,
    };
    account.email = email.map(str::to_owned);
    if let Some(email) = email {
        let mut digest = Sha256::new();
        digest.update(b"codex\0");
        digest.update(email.to_lowercase().as_bytes());
        digest.update(b"\0");
        digest.update(workspace_id.to_ascii_lowercase().as_bytes());
        digest.update(b"\0");
        account.presentation_key = Some(format!("sha256:{:x}", digest.finalize()));
    }
    account.preview_name = match (email, clean("/account/workspaceName")) {
        (Some(email), Some(workspace)) => Some(format!("{email} · {workspace}")),
        (Some(email), None) => Some(email.to_owned()),
        _ => None,
    };
    Some(account)
}

fn send(input: &mut impl Write, message: Value) -> Result<(), Error> {
    serde_json::to_writer(&mut *input, &message).map_err(|_| Error::Unavailable)?;
    input
        .write_all(b"\n")
        .and_then(|()| input.flush())
        .map_err(|_| Error::Unavailable)
}

fn response(
    output: &mut impl BufRead,
    id: u64,
    account_changed: &mut bool,
) -> Result<Value, Error> {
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
        if message.get("method").and_then(Value::as_str) == Some("account/updated") {
            *account_changed = true;
        }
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
        let windows = parse(&json!({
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
        let output = b"{\"id\":1,\"result\":{}}\n{\"method\":\"notice\"}\n{\"id\":3,\"error\":{}}\n{\"id\":2,\"result\":{\"rateLimits\":{}}}\n";
        assert!(
            exchange(&mut sent, output.as_slice())
                .unwrap()
                .windows
                .is_empty()
        );
        let methods: Vec<_> = sent
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice::<Value>(line).unwrap())
            .map(|message| message["method"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "initialized",
                "account/read",
                "account/rateLimits/read"
            ]
        );
        let error = b"{\"id\":1,\"result\":{}}\n{\"id\":3,\"result\":{\"account\":null}}\n{\"id\":2,\"error\":{}}\n";
        assert!(exchange(Vec::new(), error.as_slice()).is_err());
        assert!(parse(&json!({"unrelated": true})).is_err());
        // Milliseconds where the protocol has seconds.
        let windows = parse(&json!({"rateLimits": {"primary": {
            "usedPercent": 5, "windowDurationMins": 300, "resetsAt": 1_800_000_000_000_i64
        }}}))
        .unwrap();
        assert_eq!((windows.len(), windows[0].reset), (1, None));
    }

    #[test]
    fn signed_out_requires_an_explicit_missing_account_and_required_auth() {
        let replay = |account_read| {
            let mut replies = Vec::new();
            for message in [
                json!({"id": 1, "result": {}}),
                json!({"id": 3, "result": account_read}),
                json!({"id": 2, "error": {}}),
            ] {
                send(&mut replies, message).unwrap();
            }
            exchange(Vec::new(), replies.as_slice())
        };
        assert!(matches!(
            replay(json!({"account": null, "requiresOpenaiAuth": true})),
            Err(Error::SignedOut)
        ));
        for other in [
            json!({"account": null, "requiresOpenaiAuth": false}),
            json!({"account": null}),
            json!({"requiresOpenaiAuth": true}),
            json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}),
        ] {
            assert!(matches!(replay(other), Err(Error::Unavailable)));
        }
    }

    #[test]
    fn reset_credits_accept_main_bucket_and_direct_aliases() {
        let count = |value| reset_credits(&value).map(|(count, _)| count.get());
        assert_eq!(
            count(json!({"rateLimits":{"rateLimitResetCredits":{"available":1}}})),
            Some(1)
        );
        let ends = |resets: Value| {
            let ends = reset_credits(&json!({"rateLimitResetCredits": resets}))
                .unwrap()
                .1;
            ends.iter().map(DateTime::timestamp).collect::<Vec<_>>()
        };
        let credits = json!([
            {"status": "available", "expiresAt": 1_800_000_600},
            {"status": "redeemed", "expiresAt": 1_800_000_100},
            {"status": "available", "expires_at": "2027-01-15T08:00:00Z"},
            {"status": "available", "expiresAt": null},
        ]);
        assert_eq!(
            ends(json!({"availableCount": 3, "credits": credits})),
            [1_800_000_000, 1_800_000_600]
        );
        assert_eq!(
            ends(json!({"availableCount": 2, "nextExpiresAt": 1_800_000_600})),
            [1_800_000_600]
        );
        assert!(ends(json!({"availableCount": 2, "credits": null})).is_empty());
        assert_eq!(
            count(json!({"rate_limits":{"rate_limit_reset_credits":{"remaining_count":3}}})),
            Some(3)
        );
        assert_eq!(
            count(json!({"rateLimitsByLimitId":{
                "codex":{"rateLimitResetCredits":{"availableCount":null,"remainingCount":2}},
                "other":{"rateLimitResetCredits":{"availableCount":99}}
            }})),
            Some(2)
        );
        assert_eq!(
            count(json!({
                "rateLimitResetCredits":{"availableCount":0},
                "rateLimits":{"rateLimitResetCredits":{"availableCount":2}}
            })),
            None
        );
        assert_eq!(
            count(json!({"rateLimitsByLimitId":{
                "codex":{},
                "other":{"rateLimitResetCredits":{"availableCount":99}}
            }})),
            None
        );
    }

    #[test]
    fn reset_credits_are_separate_from_paid_credits_and_require_a_reading() {
        let replay = |response| {
            let mut replies = Vec::new();
            for message in [
                json!({"id": 1, "result": {}}),
                json!({"id": 3, "result": {"account": null}}),
                json!({"id": 2, "result": response}),
            ] {
                send(&mut replies, message).unwrap();
            }
            exchange(Vec::new(), replies.as_slice())
        };
        let payload = json!({
            "rateLimits": {
                "primary": {"usedPercent": 35, "windowDurationMins": 300, "resetsAt": 1800000120},
                "credits": {"hasCredits": true, "balance": "12.50"},
                "planType": "plus"
            },
            "rateLimitResetCredits": {"availableCount": 2}
        });
        let reading = replay(payload.clone()).unwrap();
        assert_eq!(reading.windows.len(), 1);
        assert_eq!(reading.credits, Some(Credits::Balance(12.5)));
        assert_eq!(reading.reset_credits.map(NonZeroU64::get), Some(2));
        assert_eq!(reading.plan.as_deref(), Some("plus"));
        let snake = json!({
            "rate_limits": payload["rateLimits"],
            "rate_limit_reset_credits": {"available_count": "1"}
        });
        assert_eq!(
            replay(snake).unwrap().reset_credits.map(NonZeroU64::get),
            Some(1)
        );
        for value in [
            json!(0),
            json!(-1),
            json!("invalid"),
            json!(true),
            Value::Null,
        ] {
            let mut malformed = payload.clone();
            malformed["rateLimitResetCredits"]["availableCount"] = value;
            let reading = replay(malformed).unwrap();
            assert_eq!(reading.reset_credits, None);
            assert_eq!(reading.credits, Some(Credits::Balance(12.5)));
        }
        for fallback in [
            json!({
                "rateLimits": payload["rateLimits"],
                "rateLimitResetCredits": null,
                "rate_limit_reset_credits": {"availableCount": 2}
            }),
            json!({
                "rateLimits": payload["rateLimits"],
                "rateLimitResetCredits": {"availableCount": null, "available_count": 2}
            }),
        ] {
            assert_eq!(
                replay(fallback).unwrap().reset_credits.map(NonZeroU64::get),
                Some(2)
            );
        }
        for other in [json!({"limitId": "other"}), json!({"limit_id": "other"})] {
            let mut bucket = payload["rateLimits"].clone();
            bucket
                .as_object_mut()
                .unwrap()
                .extend(other.as_object().unwrap().clone());
            bucket["rateLimitResetCredits"] = json!({"availableCount": 99});
            let reading = replay(json!({"rateLimits": bucket})).unwrap();
            assert!(!reading.windows.is_empty());
            assert_eq!(reading.reset_credits, None);
        }
        assert_eq!(
            reset_credits(&json!({"rateLimits": {
                "limitId": "codex", "limit_id": "other",
                "rateLimitResetCredits": {"availableCount": 99}
            }})),
            None
        );
        assert!(replay(json!({"rateLimitResetCredits": {"availableCount": 2}})).is_err());
        assert!(
            replay(json!({
                "rateLimits": {},
                "rateLimitResetCredits": {"availableCount": 2}
            }))
            .unwrap()
            .reset_credits
            .is_none()
        );
    }

    #[test]
    fn a_quota_without_a_plan_takes_the_one_of_the_account() {
        let plan = |account: Value, quota: Value, changed: bool| {
            let mut replies = Vec::new();
            let account = json!({"id": 3, "result": {"account": account}});
            let quota = json!({"id": 2, "result": {"rateLimits": quota}});
            send(&mut replies, json!({"id": 1, "result": {}})).unwrap();
            send(&mut replies, account).unwrap();
            if changed {
                send(&mut replies, json!({"method": "account/updated"})).unwrap();
            }
            send(&mut replies, quota).unwrap();
            exchange(Vec::new(), replies.as_slice()).unwrap().plan
        };
        let quota = json!({"primary": {"usedPercent": 35, "windowDurationMins": 300}});
        let mut named = quota.clone();
        named["planType"] = "pro".into();
        let plus = json!({"type": "chatgpt", "planType": "plus"});
        assert_eq!(
            plan(plus.clone(), quota.clone(), false).as_deref(),
            Some("plus")
        );
        assert_eq!(plan(plus.clone(), named, false).as_deref(), Some("pro"));
        assert_eq!(plan(plus, quota.clone(), true), None);
        assert_eq!(plan(Value::Null, quota, false), None);
    }

    #[test]
    fn sign_out_during_a_quota_read_discards_the_returned_quota() {
        let mut replies = Vec::new();
        for message in [
            json!({"id": 1, "result": {}}),
            json!({"id": 3, "result": {
                "userId": "fixture-user",
                "account": {"type": "chatgpt"},
                "workspaceRouting": {"chatgptAccountId": "fixture-workspace"}
            }}),
            json!({"id": 2, "result": {
                "rateLimits": {"primary": {"usedPercent": 35, "windowDurationMins": 300}},
                "rateLimitResetCredits": {"availableCount": 2}
            }}),
            json!({"id": 4, "result": {"account": null, "requiresOpenaiAuth": true}}),
        ] {
            send(&mut replies, message).unwrap();
        }
        assert!(matches!(
            exchange(Vec::new(), replies.as_slice()),
            Err(Error::SignedOut)
        ));
    }

    #[test]
    fn records_an_account_only_when_the_principal_and_workspace_are_stable() {
        fn result(id: u32, value: Value) -> String {
            json!({"id": id, "result": value}).to_string()
        }
        fn identity(user: &str, workspace: &str) -> Value {
            json!({"userId": user, "account": {"type": "chatgpt", "email": "same@example.invalid"},
                   "workspaceRouting": {"chatgptAccountId": workspace}})
        }
        let replay = |before, after| {
            let output = format!("{}\n", [
                result(1, json!({})),
                result(3, before),
                result(2, json!({"rateLimits": {"primary": {"usedPercent": 35, "windowDurationMins": 300}}})),
                result(4, after),
            ].join("\n"));
            let snapshot = exchange(Vec::new(), output.as_bytes()).unwrap();
            assert_eq!(snapshot.windows[0].used, 35.0);
            snapshot.account
        };
        let first = identity("user-one", "org-one");
        let other_user = identity("user-two", "org-one");
        let other_workspace = identity("user-one", "org-two");
        let primary = replay(first.clone(), first.clone()).unwrap();
        assert_ne!(
            primary,
            replay(other_user.clone(), other_user.clone()).unwrap()
        );
        assert_ne!(
            primary,
            replay(other_workspace.clone(), other_workspace.clone()).unwrap()
        );
        assert!(replay(first.clone(), other_workspace).is_none());
        assert!(replay(first, other_user).is_none());
        // Codex 0.164 gives no ID of the user.
        let by_email = |email: &str, workspace: &str| {
            json!({"account": {"type": "chatgpt", "email": email, "planType": "pro"},
                   "workspaceRouting": {"chatgptAccountId": workspace}})
        };
        let own = by_email("same@example.invalid", "org-one");
        let account = replay(own.clone(), own.clone()).unwrap();
        assert_eq!(account.email.as_deref(), Some("same@example.invalid"));
        for other in [
            by_email("other@example.invalid", "org-one"),
            by_email("same@example.invalid", "org-two"),
        ] {
            assert!(replay(own.clone(), other.clone()).is_none());
            assert_ne!(account, replay(other.clone(), other).unwrap());
        }
        let no_workspace = json!({"userId":"user-one", "account":{"type":"chatgpt"}});
        assert!(replay(no_workspace.clone(), no_workspace).is_none());
    }

    #[test]
    fn an_account_notification_invalidates_history_even_if_the_account_switched_back() {
        let account = json!({"userId":"user-one", "account":{"type":"chatgpt"},
            "workspaceRouting":{"chatgptAccountId":"workspace-one"}});
        let mut output = Vec::new();
        for message in [
            json!({"id":1,"result":{}}),
            json!({"id":3,"result":account}),
            json!({"method":"account/updated","params":{}}),
            json!({"id":2,"result":{"rateLimits":{}}}),
            json!({"id":4,"result":account}),
        ] {
            send(&mut output, message).unwrap();
        }
        assert!(
            exchange(Vec::new(), output.as_slice())
                .unwrap()
                .account
                .is_none()
        );
    }
}
