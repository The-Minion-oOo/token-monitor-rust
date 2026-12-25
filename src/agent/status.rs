//! `token-monitor-agent status`: what is set up and whether it works, without a secret.

use super::settings::{Role, Settings, environment_secret, path};
use super::{Sender, client, invalid, term};
use crate::hub::SECRET_ENV;
use crate::hub_endpoint::{Endpoint, read_json};
use crate::language::Language;
use crate::output::say;
use crate::scanner_report::ModelReport;
use crate::this_computer;
use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde_json::Value;
use std::io;
use std::path::Path;

/// A line of the report. The mark says that something needs attention.
struct Row {
    name: &'static str,
    value: String,
    problem: bool,
}

pub(super) fn run(folder: &Path) -> io::Result<()> {
    let settings = Settings::open(folder)?;
    let role = settings
        .role
        .ok_or_else(|| invalid("Choose a role first with token-monitor-agent setup."))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let environment = environment_secret();
    let rows = runtime.block_on(rows(&settings, role, folder, environment.as_deref()));
    for row in &rows {
        let mark = if row.problem { '!' } else { ' ' };
        say(format_args!(
            "{mark} {:<10} {}",
            row.name,
            term::printable(&row.value)
        ))?;
    }
    if rows.iter().any(|row| row.problem) {
        return Err(io::Error::other("Something needs attention."));
    }
    Ok(())
}

async fn rows(
    settings: &Settings,
    role: Role,
    folder: &Path,
    environment: Option<&str>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut add = |name, value: Result<String, String>| {
        let problem = value.is_err();
        let value = value.unwrap_or_else(|problem| problem);
        rows.push(Row {
            name,
            value,
            problem,
        });
    };
    let what = match role {
        Role::Agent => "Agent, sends the usage of this computer to a Hub",
        Role::Hub => "Hub, collects the usage of other computers",
        Role::Both => "Hub and agent, collects usage and adds that of this computer",
    };
    add("Role", Ok(what.to_owned()));
    let (address, secret, saved) = if role.serves() {
        let secret = settings.server(folder, environment).map(|_| ());
        (
            format!("http://{}", settings.bind),
            secret.and_then(|()| settings.own_secret(environment)),
            settings.own_secret.is_some(),
        )
    } else {
        (
            settings.hub.clone(),
            settings.hub_secret(environment),
            settings.secret.is_some(),
        )
    };
    let reached = match &secret {
        Ok(secret) => reach(&address, secret).await,
        Err(_) => Err("not checked without a secret"),
    };
    add(
        "Hub",
        match (role.serves(), reached) {
            (_, Ok(())) => Ok(format!("{address}, answers and accepts the secret")),
            (true, Err(NO_ANSWER)) => Ok(format!("{address}, not running now")),
            (_, Err(problem)) => Err(format!("{address}, {problem}")),
        },
    );
    add(
        "Secret",
        match (environment, saved, secret) {
            (Some(_), true, Ok(_)) => Ok(format!("from {SECRET_ENV}, before the saved one")),
            (Some(_), false, Ok(_)) => Ok(format!("from {SECRET_ENV}")),
            (None, _, Ok(_)) => Ok("saved".to_owned()),
            (_, _, Err(error)) => Err(error.to_string()),
        },
    );
    if role.sends() {
        add("Device", Ok(settings.name.clone()));
        let sender = settings.collector(folder).and_then(|mut options| {
            options.dry_run = true;
            Sender::open(options)
        });
        let scan = async {
            let sender = sender?;
            let scanner = sender.scanner()?;
            Ok::<_, io::Error>((scanner.version().await, scanner.reports().await))
        };
        match scan.await {
            Ok((version, reports)) => {
                add(
                    "Tokscale",
                    version.ok_or_else(|| {
                        let scanner = settings.scanner.display();
                        format!("{scanner} could not be started")
                    }),
                );
                add(
                    "Usage",
                    reports
                        .map(|(reports, _)| found(&reports))
                        .map_err(|error| error.to_string()),
                );
            }
            Err(error) => add("Usage", Err(error.to_string())),
        }
        add(
            "Counted",
            Ok(if sent_now() {
                "once. The app or an agent sends the usage of this computer now"
            } else {
                "once. No program sends the usage of this computer now"
            }
            .to_owned()),
        );
    }
    add(
        "At sign-in",
        Ok("nothing starts unless you added it to your system".to_owned()),
    );
    add("Settings", Ok(path(folder).display().to_string()));
    rows
}

/// Whether a program sends the usage of this computer now.
pub(super) fn sent_now() -> bool {
    this_computer::folder().is_some_and(|folder| {
        folder.is_dir()
            && this_computer::claim(&folder)
                .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
    })
}

fn found(reports: &[ModelReport; 3]) -> String {
    let [today, _, all] = reports;
    let tokens = |report: &ModelReport, tool| {
        let usage = report.tools.get(tool);
        Language::English.count(usage.map_or(0, |usage| usage.tokens.total()))
    };
    let tools: Vec<_> = all
        .tools
        .iter()
        .filter(|(_, usage)| usage.tokens.total() > 0)
        .map(|(tool, _)| {
            let (today, all) = (tokens(today, tool), tokens(all, tool));
            format!("{} {today} today, {all} in total", tool.name())
        })
        .collect();
    if tools.is_empty() {
        return "none found for the chosen tools".to_owned();
    }
    tools.join("; ")
}

const NO_ANSWER: &str = "no Hub answers at this address";

/// Looks for a Hub first, so the secret goes to nothing else.
pub(super) async fn reach(address: &str, secret: &str) -> Result<(), &'static str> {
    let endpoint = Endpoint::new(address, secret)?;
    let client = client().map_err(|_| "the Hub client could not start")?;
    let mut health = client
        .get(endpoint.resource(&["health"]))
        .send()
        .await
        .map_err(|_| NO_ANSWER)?;
    let answer: Value = read_json(&mut health, 64 * 1024)
        .await
        .map_err(|_| NO_ANSWER)?;
    if !health.status().is_success() || answer["ok"] != true || answer["role"] != "hub" {
        return Err(NO_ANSWER);
    }
    let stats = client
        .get(endpoint.resource(&["stats"]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .send()
        .await
        .map_err(|_| "the Hub stopped answering")?;
    match stats.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err("the Hub rejected the secret"),
        // An app that still reads its own usage says so.
        StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE => Ok(()),
        _ => Err("the Hub answered with an error"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::settings::Secret;
    use super::*;
    use crate::hub::{HubSettings, Server};
    use axum::{Json, Router, http::HeaderMap, routing::get};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn a_hub_is_reached_and_a_secret_goes_to_nothing_else() {
        let settings = HubSettings::new("127.0.0.1:0", "generated-secret".into()).unwrap();
        let server = Server::open(settings, true).unwrap();
        let address = format!("http://{}", server.address().unwrap());
        let running = tokio::spawn(server.serve(std::future::pending()));
        assert_eq!(reach(&address, "generated-secret").await, Ok(()));
        assert_eq!(
            reach(&address, "generated-other").await,
            Err("the Hub rejected the secret")
        );
        running.abort();

        let secrets = Arc::new(AtomicUsize::new(0));
        let seen = secrets.clone();
        let answer = move |headers: HeaderMap| async move {
            seen.fetch_add(
                usize::from(headers.contains_key("authorization")),
                Ordering::Relaxed,
            );
            Json(serde_json::json!({"ok": true}))
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/api/health", get(answer.clone()))
            .route("/api/stats", get(answer));
        let other = tokio::spawn(async move { axum::serve(listener, router).await });
        assert_eq!(reach(&address, "generated-secret").await, Err(NO_ANSWER));
        assert_eq!(secrets.load(Ordering::Relaxed), 0);
        other.abort();
    }

    #[tokio::test]
    async fn the_report_names_what_is_missing_and_never_a_secret() {
        let root = tempfile::tempdir().unwrap();
        let settings = Settings {
            bind: "127.0.0.1:1".into(),
            own_secret: Some(Secret::new("generated-own").unwrap()),
            name: "Generated".into(),
            scanner: root.path().join("missing"),
            ..Settings::default()
        };
        let text = |rows: &[Row]| {
            let lines = rows.iter().map(|row| {
                let mark = if row.problem { "! " } else { "" };
                format!("{mark}{} {}\n", row.name, row.value)
            });
            lines.collect::<String>()
        };
        let hub = rows(&settings, Role::Hub, root.path(), None).await;
        assert!(hub.iter().all(|row| !row.problem), "{}", text(&hub));
        assert!(text(&hub).contains("Hub http://127.0.0.1:1, not running now"));
        assert!(text(&hub).contains("Secret saved"));
        let both = rows(&settings, Role::Both, root.path(), Some("generated-env")).await;
        assert!(text(&both).contains("before the saved one"));
        assert!(text(&both).contains("missing could not be started"));
        assert!(text(&both).contains("! Usage Could not start Tokscale."));
        let agent = rows(&settings, Role::Agent, root.path(), None).await;
        assert!(text(&agent).contains("! Secret This role has no secret yet."));
        for rows in [hub, both, agent] {
            assert!(!text(&rows).contains("generated-"));
        }
        // Looking changes nothing.
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
