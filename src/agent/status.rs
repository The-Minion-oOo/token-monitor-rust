//! `token-monitor-agent status`: what is set up and whether it works, without a secret.

use super::settings::{Role, Settings, environment_secret, path};
use super::setup::table;
use super::texts::Text;
use super::words::Word;
use super::{Sender, client, term};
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
    let role = settings.chosen()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let environment = environment_secret();
    let rows = runtime.block_on(rows(&settings, role, folder, environment.as_deref()));
    let lines: Vec<_> = rows
        .iter()
        .map(|row| (row.name, term::printable(&row.value)))
        .collect();
    for (row, line) in rows.iter().zip(table(&lines)) {
        let mark = if row.problem { '!' } else { ' ' };
        say(format_args!("{mark} {line}"))?;
    }
    if rows.iter().any(|row| row.problem) {
        return Err(settings.problem(Text::NeedsAttention));
    }
    Ok(())
}

async fn rows(
    settings: &Settings,
    role: Role,
    folder: &Path,
    environment: Option<&str>,
) -> Vec<Row> {
    let language = settings.shown_in();
    let mut rows = Vec::new();
    let mut add = |name: Text, value: Result<String, String>| {
        let problem = value.is_err();
        let value = value.unwrap_or_else(|problem| problem);
        rows.push(Row {
            name: name.of(language),
            value,
            problem,
        });
    };
    let what = match role {
        Role::Agent => Text::RoleAgent,
        Role::Hub => Text::RoleHub,
        Role::Both => Text::RoleBoth,
    };
    add(Text::Role, Ok(what.of(language).to_owned()));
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
        Err(_) => Err(Text::HubUnchecked),
    };
    let hub = |text: Text| format!("{address}, {}", text.of(language));
    add(
        Text::HubAddress,
        match (role.serves(), reached) {
            (_, Ok(())) => Ok(hub(Text::HubWorks)),
            (true, Err(Text::NoHub)) => Ok(hub(Text::HubStopped)),
            (_, Err(problem)) => Err(hub(problem)),
        },
    );
    add(
        Text::Secret,
        match (environment, saved, secret) {
            (Some(_), true, Ok(_)) => Ok(Text::BeforeSaved.with(language, SECRET_ENV)),
            (Some(_), false, Ok(_)) => Ok(Text::FromEnvironment.with(language, SECRET_ENV)),
            (None, _, Ok(_)) => Ok(Text::SecretSaved.of(language).to_owned()),
            (_, _, Err(error)) => Err(error.to_string()),
        },
    );
    if role.sends() {
        add(Text::Device, Ok(settings.name.clone()));
        if !settings.limits.is_empty() {
            add(Text::Limits, Ok(settings.limits.clone()));
        }
        let sender = settings.collector(folder).and_then(|mut options| {
            options.dry_run = true;
            Sender::open(options, false)
        });
        let scan = async {
            let sender = sender?;
            let scanner = sender.scanner()?;
            let read = (scanner.version().await, scanner.reports().await);
            Ok::<_, io::Error>((read, scanner.left_out()))
        };
        // The scanner's own problems are in English, as in its output.
        let failed = |error: io::Error| format!("{}. {error}", Word::ScanFailed.of(language));
        match scan.await {
            Ok(((version, reports), left_out)) => {
                add(
                    Text::ScannerPath,
                    version.ok_or_else(|| {
                        let scanner = settings.scanner.display().to_string();
                        Text::ScannerMissing.with(language, &scanner)
                    }),
                );
                add(
                    Text::Usage,
                    reports
                        .map(|(reports, _)| found(&reports, language))
                        .map_err(failed),
                );
                if let Some(tools) = left_out {
                    let text = Word::RecordsLeftOut.with(language, &tools);
                    add(Text::Usage, Err(text));
                }
            }
            Err(error) => add(Text::Usage, Err(failed(error))),
        }
        let counted = if sent_now(&address) {
            Text::SentNow
        } else {
            Text::NotSentNow
        };
        add(Text::Counted, Ok(counted.of(language).to_owned()));
    }
    let added = Text::OnlyIfAdded.of(language);
    add(Text::AtSignIn, Ok(added.to_owned()));
    add(Text::Settings, Ok(path(folder).display().to_string()));
    rows
}

/// Whether a program sends the usage of this computer to this Hub now.
pub(super) fn sent_now(hub: &str) -> bool {
    let Ok(hub) = Endpoint::address(hub) else {
        return false;
    };
    this_computer::folder()
        .is_some_and(|folder| this_computer::taken(&folder, &this_computer::hub_name(&hub)))
}

fn found(reports: &[ModelReport; 3], language: Language) -> String {
    let [today, _, all] = reports;
    let tokens = |report: &ModelReport, tool| {
        let usage = report.tools.get(tool);
        language.count(usage.map_or(0, |usage| usage.tokens.total()))
    };
    let tools: Vec<_> = all
        .tools
        .iter()
        .filter(|(_, usage)| usage.tokens.total() > 0)
        .map(|(tool, _)| {
            let today = Text::CountToday.with(language, &tokens(today, tool));
            let all = Text::CountTotal.with(language, &tokens(all, tool));
            format!("{} {today}, {all}", tool.name())
        })
        .collect();
    if tools.is_empty() {
        return Text::NoneFound.of(language).to_owned();
    }
    tools.join("; ")
}

/// Looks for a Hub first, so the secret goes to nothing else.
pub(super) async fn reach(address: &str, secret: &str) -> Result<(), Text> {
    let endpoint = Endpoint::new(address, secret).map_err(|_| Text::BadHubAddress)?;
    let client = client().map_err(|_| Text::HubFailed)?;
    let mut health = client
        .get(endpoint.resource(&["health"]))
        .send()
        .await
        .map_err(|_| Text::NoHub)?;
    let answer: Value = read_json(&mut health, 64 * 1024)
        .await
        .map_err(|_| Text::NoHub)?;
    if !health.status().is_success() || answer["ok"] != true || answer["role"] != "hub" {
        return Err(Text::NoHub);
    }
    let stats = client
        .get(endpoint.resource(&["stats"]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .send()
        .await
        .map_err(|_| Text::HubFailed)?;
    match stats.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Text::SecretRejected),
        // An app that still reads its own usage says so.
        StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE => Ok(()),
        _ => Err(Text::HubFailed),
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
            Err(Text::SecretRejected)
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
        assert_eq!(reach(&address, "generated-secret").await, Err(Text::NoHub));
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
            language: Language::English,
            ..Settings::default()
        };
        let text = |rows: &[Row]| {
            let lines = rows.iter().map(|row| {
                let mark = if row.problem { "! " } else { "" };
                format!("{mark}{} {}\n", row.name, row.value)
            });
            lines.collect::<String>()
        };
        let rows_text = async |settings: &Settings, folder: &Path| {
            text(&rows(settings, Role::Hub, folder, None).await)
        };
        let hub = rows(&settings, Role::Hub, root.path(), None).await;
        assert!(hub.iter().all(|row| !row.problem), "{}", text(&hub));
        assert!(text(&hub).contains("Hub address http://127.0.0.1:1, not running now"));
        assert!(text(&hub).contains("Secret saved"));
        let both = rows(&settings, Role::Both, root.path(), Some("generated-env")).await;
        assert!(text(&both).contains("before the saved one"));
        assert!(text(&both).contains("missing could not be started"));
        assert!(text(&both).contains("! Usage Scan failed. Could not start Tokscale."));
        let agent = rows(&settings, Role::Agent, root.path(), None).await;
        assert!(text(&agent).contains("! Secret This role has no secret yet."));
        for rows in [hub, both, agent] {
            assert!(!text(&rows).contains("generated-"));
        }
        let japanese = Settings {
            language: Language::Japanese,
            ..settings
        };
        let hub = rows_text(&japanese, root.path()).await;
        assert!(hub.contains("現在は動作していません"), "{hub}");
        // Looking changes nothing.
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
