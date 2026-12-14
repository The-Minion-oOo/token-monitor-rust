pub(crate) mod scan;

use crate::hub::{DEFAULT_BIND, SECRET_ENV};
use crate::hub_endpoint::{Endpoint, read_json};
use crate::profile_json;
use crate::scanner_report::{ScannerClient, Tool};
use crate::standalone;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

const HELP: &str = "Usage: token-monitor-agent [--hub <URL>] [--scanner <path>] [--state-dir <directory>] [--clients <comma-separated IDs>] [--name <device name>] [--interval <seconds>] [--once | --dry-run]";

struct Options {
    hub: String,
    scanner: PathBuf,
    state: PathBuf,
    clients: Vec<ScannerClient>,
    name: String,
    interval: Duration,
    once: bool,
    dry_run: bool,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = OsString>) -> io::Result<Option<Self>> {
        let mut options = Self {
            hub: format!("http://{DEFAULT_BIND}"),
            scanner: PathBuf::from("tokscale"),
            state: PathBuf::from("agent-data"),
            clients: parse_clients("codex,claude")?,
            name: "Token Monitor Agent".to_owned(),
            interval: Duration::from_secs(300),
            once: false,
            dry_run: false,
        };
        while let Some(arg) = args.next() {
            let mut next = || {
                args.next()
                    .filter(|value| {
                        !value.is_empty() && !value.as_encoded_bytes().starts_with(b"-")
                    })
                    .ok_or_else(|| invalid("An agent option is missing its value."))
            };
            match arg.to_str() {
                Some("--help" | "-h") => return Ok(None),
                Some("--hub") => options.hub = text(next()?)?,
                Some("--scanner") => options.scanner = next()?.into(),
                Some("--state-dir") => options.state = next()?.into(),
                Some("--clients") => options.clients = parse_clients(&text(next()?)?)?,
                Some("--name") => {
                    let value = text(next()?)?;
                    if value.trim().is_empty()
                        || value.chars().count() > 120
                        || value.chars().any(char::is_control)
                    {
                        return Err(invalid("Choose a device name from 1 to 120 characters."));
                    }
                    options.name = value.trim().to_owned();
                }
                Some("--interval") => {
                    let seconds = text(next()?)?
                        .parse()
                        .ok()
                        .filter(|seconds| (1..=1800).contains(seconds))
                        .ok_or_else(|| invalid("Choose an interval from 1 to 1800 seconds."))?;
                    options.interval = Duration::from_secs(seconds);
                }
                Some("--once") => options.once = true,
                Some("--dry-run") => options.dry_run = true,
                _ => {
                    return Err(invalid(
                        "Unknown agent option. Use --help for the supported options.",
                    ));
                }
            }
        }
        Ok(Some(options))
    }
}

fn parse_clients(value: &str) -> io::Result<Vec<ScannerClient>> {
    let mut clients = Vec::new();
    for id in value.split(',') {
        let deserializer =
            serde::de::value::StrDeserializer::<serde::de::value::Error>::new(id.trim());
        let mut client = ScannerClient::deserialize(deserializer)
            .map_err(|_| invalid("Use supported Tokscale client IDs."))?;
        if client.id == client.tool.id() {
            client.id = client.tool.scanner_id();
        }
        if !clients.contains(&client) {
            clients.push(client);
        }
    }
    Ok(clients)
}

fn text(value: OsString) -> io::Result<String> {
    value
        .into_string()
        .map_err(|_| invalid("This agent option requires UTF-8 text."))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    id: Option<uuid::Uuid>,
}

impl Identity {
    fn open(root: &std::path::Path) -> io::Result<String> {
        let path = root.join("identity.json");
        let id = match profile_json::read::<Self>(&path)?.id {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4();
                profile_json::write(&path, &Self { id: Some(id) })?;
                id
            }
        };
        Ok(id.to_string())
    }
}

pub(crate) fn run() -> io::Result<()> {
    let Some(options) = Options::parse(std::env::args_os().skip(1))? else {
        println!("{HELP}\nSet {SECRET_ENV} before uploading usage.");
        return Ok(());
    };
    let endpoint = if options.dry_run {
        None
    } else {
        let secret = std::env::var(SECRET_ENV).unwrap_or_default();
        Some(Endpoint::new(&options.hub, &secret).map_err(invalid)?)
    };
    let temporary;
    let _lock;
    let (device, cache) = if options.dry_run {
        temporary = tempfile::tempdir()?;
        let cache = temporary.path().join("tokscale");
        if options
            .clients
            .iter()
            .any(|client| client.tool == Tool::Cursor)
        {
            scan::stage_cursor_cache(&options.state.join("tokscale"), &cache)?;
        }
        ("dry-run".to_owned(), cache)
    } else {
        _lock = profile_json::lock_directory(&options.state, ".agent.lock")?;
        (
            Identity::open(&options.state)?,
            options.state.join("tokscale"),
        )
    };
    std::fs::create_dir_all(&cache)?;
    let scanner = scan::Scanner::new(&options.scanner, options.clients, cache)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::select! {
            result = run_agent(&scanner, endpoint, &device, &options.name, options.once, options.interval) => result,
            result = standalone::shutdown() => result,
        }
    })
}

async fn run_agent(
    scanner: &scan::Scanner<'_>,
    endpoint: Option<Endpoint>,
    device: &str,
    name: &str,
    once: bool,
    interval: Duration,
) -> io::Result<()> {
    let Some(endpoint) = endpoint else {
        let body = scanner.collect(device, name, interval).await?;
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(());
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| io::Error::other("Could not start the Hub client."))?;
    let mut retry = Duration::from_secs(1);
    loop {
        let result: io::Result<Value> = async {
            let body = scanner.collect(device, name, interval).await?;
            upload(&client, &endpoint, device, &body).await?;
            Ok(body)
        }
        .await;
        let delay = match result {
            Ok(body) => {
                println!(
                    "Shared {} Today tokens.",
                    body["periods"]["today"]["totalTokens"]
                );
                if once {
                    return Ok(());
                }
                retry = Duration::from_secs(1);
                interval
            }
            Err(error) if once || error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(error);
            }
            Err(error) => {
                eprintln!("{error} Retrying.");
                let delay = retry;
                retry = (retry * 2).min(Duration::from_secs(30));
                delay.min(interval)
            }
        };
        tokio::time::sleep(delay).await;
    }
}

async fn upload(
    client: &reqwest::Client,
    endpoint: &Endpoint,
    device: &str,
    body: &Value,
) -> io::Result<()> {
    let rejected = || io::Error::other("The Hub did not accept the usage update.");
    let bytes = serde_json::to_vec(body)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(io::Error::other(
            "The usage update exceeds the Hub upload limit.",
        ));
    }
    let mut response = client
        .post(endpoint.resource(&["ingest"]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .header("x-token-monitor-response", "minimal")
        .body(bytes)
        .send()
        .await
        .map_err(|_| rejected())?;
    match response.status() {
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The Hub rejected the agent secret.",
        )),
        reqwest::StatusCode::OK => {
            let ack: Value = read_json(&mut response, 16 * 1024)
                .await
                .map_err(|_| rejected())?;
            if ack["ok"] == true && ack["deviceId"] == device {
                Ok(())
            } else {
                Err(rejected())
            }
        }
        _ => Err(rejected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_option_value_cannot_consume_dry_run() {
        for option in [
            "--name",
            "--scanner",
            "--hub",
            "--state-dir",
            "--clients",
            "--interval",
        ] {
            assert!(Options::parse([option, "--dry-run"].into_iter().map(OsString::from)).is_err());
        }
        assert!(
            Options::parse(["--dry-run"].into_iter().map(OsString::from))
                .unwrap()
                .unwrap()
                .dry_run
        );
    }

    #[test]
    fn explicit_client_variants_keep_their_scanner_scope() {
        let clients = parse_clients("devin-cli, devin-desktop, devin-cli").unwrap();
        assert_eq!(
            clients.iter().map(|client| client.id).collect::<Vec<_>>(),
            ["devin-cli", "devin-desktop"]
        );
        assert_eq!(parse_clients("mimo").unwrap()[0].id, "micode");
    }
}
