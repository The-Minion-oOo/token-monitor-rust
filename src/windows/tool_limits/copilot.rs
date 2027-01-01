use std::env;
use std::fs;
use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, NaiveDate, Utc};
use copilot_sdk::{Client, ClientMode, rpc::AccountGetQuotaResult};
use tokio::io::{AsyncReadExt, AsyncWrite};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};

use crate::platform::{ChildJob, spawn_in_job};
use crate::windows::proxy;

use super::{
    Error, cli,
    readings::{Amount, Snapshot, meter},
};

const AUTH_ENV: &str = "COPILOT_SDK_AUTH_TOKEN";
const PROTOCOL_VERSION: u32 = 4;
/// The start of the name of the folder each check gives the CLI as its home.
const HOME: &str = "token-monitor-copilot-";
/// A check ends long before this, so an older folder isn't in use.
const LEFT_BEHIND: Duration = Duration::from_secs(10 * 60);

#[cfg(test)]
mod tests;

/// Removes the folders that checks left in `temp` when the app ended before them.
pub(super) fn clean_up(temp: &Path, now: SystemTime) {
    for folder in fs::read_dir(temp).into_iter().flatten().flatten() {
        let name = folder.file_name();
        let suffix = name.to_str().and_then(|name| name.strip_prefix(HOME));
        let ours = suffix.is_some_and(|suffix| {
            suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
        // A link to a folder isn't a folder here.
        let old = folder.metadata().is_ok_and(|data| {
            let age = data.modified().map(|at| now.duration_since(at));
            data.is_dir() && matches!(age, Ok(Ok(age)) if age > LEFT_BEHIND)
        });
        if ours && old {
            let _ = fs::remove_dir_all(folder.path());
        }
    }
}

pub(super) fn valid_token(token: &str) -> bool {
    ["gho_", "ghu_", "github_pat_"].into_iter().any(|prefix| {
        token.strip_prefix(prefix).is_some_and(|body| {
            !body.is_empty()
                && token.len() <= super::MAX_KEY_LENGTH
                && body
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
    })
}

pub(super) fn check(token: &str, cancelled: &AtomicBool) -> Result<Snapshot, Error> {
    if !valid_token(token) {
        return Err(Error::Unauthorized);
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let executable = cli::executable("copilot").ok_or(Error::MissingCli)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::Unavailable)?;
    let result = runtime.block_on(read(&executable, token, cancelled));
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

async fn read(exe: &Path, token: &str, cancelled: &AtomicBool) -> Result<Snapshot, Error> {
    let home = tempfile::Builder::new()
        .prefix(HOME)
        .tempdir()
        .map_err(|_| Error::Unavailable)?;
    let home = home.path();
    let mut version = command(exe, home)?;
    version.args(["--version", "--no-auto-update", "--no-auto-login"]);
    let mut version = Probe::start(version).await?;
    let version_result = bounded(Duration::from_secs(5), cancelled, async {
        let mut output = Vec::new();
        let stdout = version.child.stdout.take().ok_or(Error::CliFailed)?;
        stdout
            .take(4097)
            .read_to_end(&mut output)
            .await
            .map_err(|_| Error::CliFailed)?;
        let exit = version.child.wait().await.map_err(|_| Error::CliFailed)?;
        let text = std::str::from_utf8(&output).map_err(|_| Error::CopilotCliVersion)?;
        if !exit.success()
            || output.len() > 4096
            || !text
                .lines()
                .any(|line| line.trim() == "GitHub Copilot CLI 1.0.125.")
        {
            return Err(Error::CopilotCliVersion);
        }
        Ok(())
    })
    .await;
    version.stop().await?;
    version_result?;
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }

    let mut server = command(exe, home)?;
    server
        .args([
            "--server",
            "--stdio",
            "--no-auto-update",
            "--log-level",
            "none",
            "--auth-token-env",
            AUTH_ENV,
            "--no-auto-login",
        ])
        .env(AUTH_ENV, token)
        .stdin(Stdio::piped());
    let mut server = Probe::start(server).await?;
    let result = async {
        let writer = server.child.stdin.take().ok_or(Error::CliFailed)?;
        let reader = server.child.stdout.take().ok_or(Error::CliFailed)?;
        exchange(reader, writer, home, cancelled).await
    }
    .await;
    server.stop().await?;
    result
}

fn command(exe: &Path, home: &Path) -> Result<Command, Error> {
    let command = if cfg!(windows) {
        // It needs no more than this there.
        let system = [
            "SYSTEMROOT",
            "SYSTEMDRIVE",
            "WINDIR",
            "TEMP",
            "TMP",
            "COMSPEC",
        ];
        let names = system.into_iter().chain(proxy::VARIABLES);
        let mut command = std::process::Command::new(exe);
        command
            .env_clear()
            .envs(names.filter_map(|name| Some((name, env::var_os(name)?))));
        proxy::apply(&mut command).map_err(|_| Error::Unavailable)?;
        command
    } else {
        cli::command(exe, &[])?
    };
    let mut command = Command::from(command);
    command
        .current_dir(home)
        .kill_on_drop(true)
        .env("COPILOT_HOME", home)
        .env("COPILOT_DISABLE_KEYTAR", "1")
        .env("COPILOT_TELEMETRY_DISABLED", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(command)
}

struct Probe {
    child: Child,
    job: ChildJob,
}

impl Probe {
    async fn start(command: Command) -> Result<Self, Error> {
        let started = spawn_in_job(command).await;
        let (child, job) = started.ok_or(Error::CliFailed)?;
        Ok(Self { child, job })
    }

    async fn stop(mut self) -> Result<(), Error> {
        drop(self.job);
        timeout(Duration::from_secs(2), self.child.wait())
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::CliFailed)?;
        Ok(())
    }
}

async fn bounded<T>(
    limit: Duration,
    cancelled: &AtomicBool,
    task: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    let watch_cancelled = async {
        while !cancelled.load(Ordering::Relaxed) {
            sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::select! {
        biased;
        () = watch_cancelled => Err(Error::Unavailable),
        result = timeout(limit, task) => result.unwrap_or(Err(Error::Timeout)),
    }
}

async fn exchange(
    reader: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    writer: impl AsyncWrite + Unpin + Send + 'static,
    home: &Path,
    cancelled: &AtomicBool,
) -> Result<Snapshot, Error> {
    let client = Client::from_streams(ClientMode::Empty, reader, writer, home.to_owned())
        .map_err(|_| Error::CliFailed)?;
    let result = bounded(Duration::from_secs(10), cancelled, async {
        client
            .verify_protocol_version()
            .await
            .map_err(|_| Error::CopilotCliVersion)?;
        if client.protocol_version() != Some(PROTOCOL_VERSION) {
            return Err(Error::CopilotCliVersion);
        }
        match client.rpc().account().get_quota().await {
            Ok(result) => snapshot(result),
            Err(error) => {
                // The CLI keeps why it couldn't sign in. This asks GitHub nothing.
                let auth = client.rpc().account().get_current_auth().await;
                let reasons = auth.ok().and_then(|auth| auth.auth_errors);
                let reasons = reasons.unwrap_or_default();
                let mut reasons = reasons.iter().map(String::as_str).chain(error.message());
                Err(if reasons.any(refused) {
                    Error::Unauthorized
                } else {
                    Error::Unavailable
                })
            }
        }
    })
    .await;
    if !matches!(
        timeout(Duration::from_secs(1), client.stop()).await,
        Ok(Ok(()))
    ) {
        client.force_stop();
    }
    result
}

/// Whether the CLI says that GitHub refused the token. It has no code for that, and being
/// offline fails the sign-in too, so only GitHub's own answer counts.
fn refused(reason: &str) -> bool {
    reason
        .split(|letter: char| !letter.is_ascii_alphanumeric())
        .any(|word| word == "401")
        || reason.to_ascii_lowercase().contains("bad credentials")
}

fn snapshot(result: AccountGetQuotaResult) -> Result<Snapshot, Error> {
    let mut rows = Vec::new();
    for (id, label) in [
        ("premium_interactions", "Premium requests"),
        ("chat", "Chat requests"),
        ("completions", "Code completions"),
    ] {
        let Some(quota) = result.quota_snapshots.get(id) else {
            continue;
        };
        if quota.is_unlimited_entitlement || quota.entitlement_requests == -1 {
            rows.push(meter(label, Amount::Unlimited, None));
            continue;
        }
        if quota.entitlement_requests <= 0
            || quota.used_requests < 0
            || !quota.remaining_percentage.is_finite()
        {
            continue;
        }
        let reset = quota.reset_date.as_deref().and_then(|date| {
            DateTime::parse_from_rfc3339(date)
                .ok()
                .map(|time| time.with_timezone(&Utc))
                .or_else(|| {
                    NaiveDate::parse_from_str(date, "%Y-%m-%d")
                        .ok()?
                        .and_hms_opt(0, 0, 0)
                        .map(|date| date.and_utc())
                })
        });
        // The reference app caps the meter and reports the full overage beside it.
        let used = (100.0 - quota.remaining_percentage).max(0.0);
        let mut row = meter(label, Amount::Used(used.min(100.0)), reset);
        let requests = format!(
            "{} of {} requests used",
            quota.used_requests, quota.entitlement_requests
        );
        row.detail = Some(if used > 100.0 {
            format!("{}% used · {requests}", used.round())
        } else {
            requests
        });
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(Error::Unavailable);
    }
    Ok(Snapshot {
        rows,
        observed: Utc::now(),
        spending_enabled: None,
        plan: None,
        notices: Vec::new(),
        accounts: Vec::new(),
        name: None,
    })
}
