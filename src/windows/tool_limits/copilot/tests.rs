use super::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader, split};

async fn read_frame(reader: &mut (impl AsyncBufRead + Unpin)) -> Value {
    let mut length = None;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut data = vec![0; length.unwrap()];
    reader.read_exact(&mut data).await.unwrap();
    serde_json::from_slice(&data).unwrap()
}

const FIXTURE_ROLE: &str = "TOKEN_MONITOR_COPILOT_FIXTURE_ROLE";
const FIXTURE_TEST: &str = "windows::tool_limits::copilot::tests::process_tree_fixture";

#[test]
fn process_tree_fixture() {
    match env::var(FIXTURE_ROLE).as_deref() {
        Ok("launcher") => {
            let mut command = std::process::Command::new(env::current_exe().unwrap());
            command
                .args(["--exact", FIXTURE_TEST, "--nocapture"])
                .env(FIXTURE_ROLE, "descendant");
            #[cfg(windows)]
            crate::platform::in_background(&mut command);
            let mut child = command.spawn().unwrap();
            println!("fixture descendant {}", child.id());
            child.wait().unwrap();
            return;
        }
        Ok("descendant") => assert_eq!(env::var(AUTH_ENV).as_deref(), Ok("gho_fixture")),
        _ => return,
    }
    std::thread::sleep(Duration::from_secs(20));
}

#[tokio::test]
async fn copilot_job_owns_immediately_spawned_descendants() {
    #[cfg(windows)]
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    #[cfg(windows)]
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    #[cfg(windows)]
    use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
    #[cfg(windows)]
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    #[cfg(windows)]
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
    };

    let home = tempfile::tempdir().unwrap();
    let mut fixture = command(&env::current_exe().unwrap(), home.path()).unwrap();
    fixture
        .args(["--exact", FIXTURE_TEST, "--nocapture"])
        .env(FIXTURE_ROLE, "launcher")
        .env(AUTH_ENV, "gho_fixture");
    let mut probe = Probe::start(fixture).await.unwrap();
    let mut output = BufReader::new(probe.child.stdout.take().unwrap()).lines();
    let _pid: u32 = timeout(Duration::from_secs(8), async {
        loop {
            let row = output.next_line().await.unwrap().unwrap();
            if let Some(id) = row.strip_prefix("fixture descendant ") {
                break id.parse().unwrap();
            }
        }
    })
    .await
    .unwrap();
    #[cfg(windows)]
    // The child is still alive. A waiting handle also verifies that closing the job ends it.
    let child = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, _pid);
        assert!(!handle.is_null());
        let child = OwnedHandle::from_raw_handle(handle);
        let mut in_job = 0;
        assert_ne!(
            IsProcessInJob(
                child.as_raw_handle(),
                probe.job.as_raw_handle(),
                &mut in_job
            ),
            0
        );
        assert_ne!(in_job, 0);
        child
    };
    probe.stop().await.unwrap();
    // The descendant would keep its end of the pipe open for 20 seconds.
    let rest = async { while output.next_line().await.unwrap().is_some() {} };
    timeout(Duration::from_secs(8), rest).await.unwrap();
    #[cfg(windows)]
    assert_eq!(
        unsafe { WaitForSingleObject(child.as_raw_handle(), 2_000) },
        WAIT_OBJECT_0
    );
}

async fn reply_frame(writer: &mut (impl AsyncWriteExt + Unpin), id: &Value, data: Value) {
    send_frame(writer, json!({"jsonrpc":"2.0","id":id,"result":data})).await;
}

async fn send_frame(writer: &mut (impl AsyncWriteExt + Unpin), frame: Value) {
    let body = serde_json::to_vec(&frame).unwrap();
    writer
        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await
        .unwrap();
    writer.write_all(&body).await.unwrap();
    writer.flush().await.unwrap();
}

#[tokio::test]
async fn copilot_checks_only_account_quota_over_stdio() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let (reader, writer) = split(client);
    let (requests, mut replies) = split(server);
    let server = tokio::spawn(async move {
        let mut requests = BufReader::new(requests);
        let connect = read_frame(&mut requests).await;
        assert_eq!(connect["method"], "connect");
        reply_frame(
            &mut replies,
            &connect["id"],
            json!({"ok":true,"protocolVersion":4,"version":"fixture"}),
        )
        .await;
        let quota = read_frame(&mut requests).await;
        assert_eq!(quota["method"], "account.getQuota");
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../benchmarks/copilot_quota_fixtures.json"
        ))
        .unwrap();
        reply_frame(&mut replies, &quota["id"], fixture["sdk"].clone()).await;
    });
    let response = exchange(reader, writer, Path::new("."), &AtomicBool::new(false))
        .await
        .unwrap();
    server.await.unwrap();
    assert_eq!(response.rows.len(), 2);
    assert_eq!(response.rows[0].amount, Amount::Used(25.0));
    assert_eq!(
        response.rows[0].resets_at,
        Some("2027-01-01T00:00:00Z".parse().unwrap())
    );
    assert_eq!(response.rows[1].amount, Amount::Unlimited);
    assert_eq!(response.rows[1].resets_at, None);
}

#[tokio::test]
async fn a_token_github_refused_is_told_from_a_failed_request() {
    for (message, auth, expected) in [
        (
            "Request failed",
            json!({"authErrors":["GitHub API 401: Bad credentials"]}),
            Error::Unauthorized,
        ),
        (
            "GET /copilot_internal/user returned 401",
            json!({}),
            Error::Unauthorized,
        ),
        (
            "Request failed",
            json!({"authErrors":["fetch failed"]}),
            Error::Unavailable,
        ),
        ("Request 14012 failed", json!({}), Error::Unavailable),
    ] {
        let (client, server) = tokio::io::duplex(16 * 1024);
        let (reader, writer) = split(client);
        let (requests, mut replies) = split(server);
        let server = tokio::spawn(async move {
            let mut requests = BufReader::new(requests);
            let connect = read_frame(&mut requests).await;
            let ready = json!({"ok":true,"protocolVersion":4,"version":"fixture"});
            reply_frame(&mut replies, &connect["id"], ready).await;
            let quota = read_frame(&mut requests).await;
            let error = json!({"code":-32603,"message":message});
            send_frame(
                &mut replies,
                json!({"jsonrpc":"2.0","id":quota["id"],"error":error}),
            )
            .await;
            let current = read_frame(&mut requests).await;
            assert_eq!(current["method"], "account.getCurrentAuth");
            reply_frame(&mut replies, &current["id"], auth).await;
        });
        let result = exchange(reader, writer, Path::new("."), &AtomicBool::new(false)).await;
        server.await.unwrap();
        assert_eq!(result.err(), Some(expected), "{message}");
    }
}

#[test]
fn copilot_gets_the_usual_folders_outside_windows() {
    let home = tempfile::tempdir().unwrap();
    let command = command(&env::current_exe().unwrap(), home.path()).unwrap();
    let names: Vec<_> = command.as_std().get_envs().map(|(name, _)| name).collect();
    assert!(names.iter().any(|name| *name == "COPILOT_HOME"));
    assert_eq!(names.iter().any(|name| *name == "PATH"), !cfg!(windows));
    assert_eq!(names.iter().any(|name| *name == "HOME"), {
        !cfg!(windows) && env::var_os("HOME").is_some()
    });
}

#[test]
fn only_old_folders_of_this_app_are_cleaned_up() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::Builder::new()
        .prefix(HOME)
        .tempdir_in(root.path())
        .unwrap();
    let home = home.keep();
    fs::write(home.join("config.json"), "{}").unwrap();
    let elsewhere = root.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("kept"), "").unwrap();
    let path = |name: &str| root.path().join(name);
    let link = path("token-monitor-copilot-link00");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&elsewhere, &link).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&elsewhere, &link).is_ok();
    fs::write(path("token-monitor-copilot-file00"), "").unwrap();
    fs::create_dir(path("token-monitor-copilot-notes-2026")).unwrap();
    let now = SystemTime::now();
    clean_up(root.path(), now);
    assert!(home.exists(), "a check can still use it");
    clean_up(root.path(), now + LEFT_BEHIND * 2);
    assert!(!home.exists() && elsewhere.join("kept").exists());
    assert!(path("token-monitor-copilot-file00").exists());
    assert!(path("token-monitor-copilot-notes-2026").exists());
    assert!(!linked || link.symlink_metadata().is_ok());
}

#[test]
fn copilot_overage_keeps_the_row_and_rejects_non_finite_percentages() {
    let read = |remaining: f64, used: i64| {
        let mut fixture: Value = serde_json::from_str(include_str!(
            "../../../../benchmarks/copilot_quota_fixtures.json"
        ))
        .unwrap();
        fixture["sdk"]["quotaSnapshots"]["premium_interactions"]["usedRequests"] = used.into();
        let mut result: AccountGetQuotaResult =
            serde_json::from_value(fixture["sdk"].take()).unwrap();
        result
            .quota_snapshots
            .get_mut("premium_interactions")
            .unwrap()
            .remaining_percentage = remaining;
        snapshot(result).unwrap().rows.remove(0)
    };
    let overage = read(-30.0, 130);
    assert_eq!(overage.label, "Premium requests");
    assert_eq!(overage.amount, Amount::Used(100.0));
    assert_eq!(
        overage.detail.as_deref(),
        Some("130% used · 130 of 100 requests used")
    );
    assert_eq!(read(120.0, 0).amount, Amount::Used(0.0));
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(read(invalid, 25).label, "Chat requests");
    }
}

#[tokio::test]
async fn copilot_checks_refuse_missing_protocol_and_cancellation() {
    let (client, server) = tokio::io::duplex(4096);
    let (reader, writer) = split(client);
    let (requests, mut replies) = split(server);
    let server = tokio::spawn(async move {
        let mut requests = BufReader::new(requests);
        let connect = read_frame(&mut requests).await;
        reply_frame(&mut replies, &connect["id"], json!({"ok":true})).await;
        let mut unexpected = String::new();
        assert_eq!(requests.read_line(&mut unexpected).await.unwrap(), 0);
    });
    assert_eq!(
        exchange(reader, writer, Path::new("."), &AtomicBool::new(false)).await,
        Err(Error::CopilotCliVersion)
    );
    server.await.unwrap();
    assert_eq!(
        bounded(
            Duration::from_secs(4),
            &AtomicBool::new(true),
            std::future::pending::<Result<(), Error>>()
        )
        .await,
        Err(Error::Unavailable)
    );
    assert!(valid_token("gho_fixture"));
    assert!(!valid_token("ghp_fixture"));
    assert!(!valid_token("gho_fixture\nsecret"));
}
