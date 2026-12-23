use std::env;
use std::future::Future;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Stdio;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use copilot_sdk::{Client, ClientMode, rpc::AccountGetQuotaResult};
use tokio::io::{AsyncReadExt, AsyncWrite};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessIdOfThread, OpenThread, ResumeThread,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

use super::{
    Error, cli,
    readings::{Amount, Snapshot, meter},
};

const AUTH_ENV: &str = "COPILOT_SDK_AUTH_TOKEN";
const PROTOCOL_VERSION: u32 = 4;

#[cfg(test)]
mod tests;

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
        .prefix("token-monitor-copilot-")
        .tempdir()
        .map_err(|_| Error::Unavailable)?;
    let home = home.path();
    let mut version = command(exe, home);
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

    let mut server = command(exe, home);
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

fn command(exe: &Path, home: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .env_clear()
        .current_dir(home)
        .kill_on_drop(true)
        .env("COPILOT_HOME", home)
        .env("COPILOT_DISABLE_KEYTAR", "1")
        .env("COPILOT_TELEMETRY_DISABLED", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in [
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "WINDIR",
        "TEMP",
        "TMP",
        "COMSPEC",
    ] {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

struct Probe {
    child: Child,
    job: OwnedHandle,
}

impl Probe {
    async fn start(mut command: Command) -> Result<Self, Error> {
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        let mut child = command.spawn().map_err(|_| Error::CliFailed)?;
        drop(command);
        if let Some(job) = child_job(&child)
            && child.id().is_some_and(resume_primary_thread)
        {
            Ok(Self { child, job })
        } else {
            let _ = timeout(Duration::from_secs(2), child.kill()).await;
            Err(Error::CliFailed)
        }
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

fn resume_primary_thread(pid: u32) -> bool {
    // The child has not executed. Verify the owner of its only thread before resuming it.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut primary = None;
        let mut next = Thread32First(snapshot.as_raw_handle(), &mut entry);
        while next != 0 {
            if entry.th32OwnerProcessID == pid && primary.replace(entry.th32ThreadID).is_some() {
                return false;
            }
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            next = Thread32Next(snapshot.as_raw_handle(), &mut entry);
        }
        let Some(thread_id) = primary else {
            return false;
        };
        let thread = OpenThread(
            THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
            0,
            thread_id,
        );
        if thread.is_null() {
            return false;
        }
        let thread = OwnedHandle::from_raw_handle(thread);
        GetProcessIdOfThread(thread.as_raw_handle()) == pid
            && ResumeThread(thread.as_raw_handle()) == 1
    }
}

fn child_job(child: &Child) -> Option<OwnedHandle> {
    let process = child.raw_handle()?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // The owned, unnamed job closes on every exit and terminates any live members.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(job);
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
        {
            return None;
        }
        Some(job)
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
        let result = client
            .rpc()
            .account()
            .get_quota()
            .await
            .map_err(|_| Error::Unavailable)?;
        snapshot(result)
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
        notices: Vec::new(),
    })
}
