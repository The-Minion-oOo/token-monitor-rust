use super::data::{PROVIDERS, Provider, Reading};
use crate::profile_json;
use chrono::{DateTime, Utc};
use eframe::egui::Context;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinSet;

const LIMIT: usize = 512 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) struct Request {
    pub(super) revision: u64,
    pub(super) sources: Vec<usize>,
}

pub(super) struct Report {
    pub(super) revision: u64,
    pub(super) checked: DateTime<Utc>,
    pub(super) readings: BTreeMap<usize, Option<Reading>>,
}

#[derive(Clone)]
pub(super) enum Source {
    Public,
    Fixture(PathBuf),
}

pub(super) struct Worker {
    pub(super) request: watch::Sender<Option<Request>>,
    pub(super) reports: Receiver<Report>,
}

impl Worker {
    pub(super) fn start(ctx: Context, source: Source) -> io::Result<Self> {
        let (request, mut desired) = watch::channel::<Option<Request>>(None);
        let (sender, reports) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        thread::Builder::new()
            .name("provider-status".into())
            .spawn(move || {
                runtime.block_on(async {
                    let client = matches!(source, Source::Public).then(client).flatten();
                    while desired.changed().await.is_ok() {
                        let request = desired.borrow_and_update().clone();
                        let Some(request) = request else {
                            continue;
                        };
                        let checked = Utc::now();
                        let mut cancellation = desired.clone();
                        let report = tokio::select! {
                            biased;
                            changed = cancellation.changed() => {
                                if changed.is_err() {
                                    break;
                                }
                                None
                            }
                            readings = fetch(&source, client.as_ref(), &request.sources) => {
                                Some(Report { revision: request.revision, checked, readings })
                            }
                        };
                        if let Some(report) = report {
                            if sender.send(report).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                    }
                });
            })?;
        Ok(Self { request, reports })
    }
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .connect_timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .no_proxy()
        .user_agent(concat!("TokenMonitorRust/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()
}

async fn read_response(mut response: reqwest::Response) -> Option<Vec<u8>> {
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|len| len > LIMIT as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > LIMIT - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

async fn fetch_one(client: reqwest::Client, provider: &'static Provider) -> Option<Reading> {
    let response = client
        .get(provider.endpoint)
        .header(reqwest::header::ACCEPT, provider.content_type())
        .send()
        .await
        .ok()?;
    provider.read(&read_response(response).await?)
}

async fn fetch(
    source: &Source,
    client: Option<&reqwest::Client>,
    sources: &[usize],
) -> BTreeMap<usize, Option<Reading>> {
    let mut readings = sources
        .iter()
        .map(|index| (*index, None))
        .collect::<BTreeMap<_, _>>();
    if let Source::Fixture(path) = source {
        let fixture =
            profile_json::read_limited::<BTreeMap<String, String>>(path, 2 * LIMIT as u64).ok();
        for (&index, reading) in &mut readings {
            let provider = &PROVIDERS[index];
            *reading = fixture
                .as_ref()
                .and_then(|fixture| fixture.get(provider.id))
                .filter(|body| body.len() <= LIMIT)
                .and_then(|body| provider.read(body.as_bytes()));
        }
    } else if let Some(client) = client {
        let mut requests = JoinSet::new();
        for &index in sources {
            let client = client.clone();
            requests.spawn(async move { (index, fetch_one(client, &PROVIDERS[index]).await) });
        }
        while let Some(result) = requests.join_next().await {
            if let Ok((index, reading)) = result {
                readings.insert(index, reading);
            }
        }
    }
    readings
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve(header: &str, chunks: Vec<Vec<u8>>, delay: Duration) -> String {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let header = format!("HTTP/1.1 {header}\r\nConnection: close\r\n\r\n");
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = socket.read(&mut request).await;
            if socket.write_all(header.as_bytes()).await.is_ok() {
                tokio::time::sleep(delay).await;
                for chunk in chunks {
                    if socket.write_all(&chunk).await.is_err() {
                        break;
                    }
                }
            }
        });
        url
    }

    #[tokio::test]
    async fn caps_declared_and_streamed_bodies_and_rejects_http_errors() {
        let test_client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let oversized = format!("200 OK\r\nContent-Length: {}", LIMIT + 1);
        let url = serve(&oversized, vec![], Duration::ZERO).await;
        assert!(
            read_response(test_client.get(url).send().await.unwrap())
                .await
                .is_none()
        );
        let url = serve("200 OK", vec![vec![b'x'; LIMIT + 1]], Duration::ZERO).await;
        assert!(
            read_response(test_client.get(url).send().await.unwrap())
                .await
                .is_none()
        );
        let url = serve(
            "503 Service Unavailable\r\nContent-Length: 2",
            vec![b"{}".to_vec()],
            Duration::ZERO,
        )
        .await;
        assert!(
            read_response(test_client.get(url).send().await.unwrap())
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn stalled_body_stops_at_the_request_deadline() {
        let test_client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(500))
            .build()
            .unwrap();
        let url = serve(
            "200 OK\r\nContent-Length: 2",
            vec![b"{}".to_vec()],
            Duration::from_secs(2),
        )
        .await;
        assert!(
            read_response(test_client.get(url).send().await.unwrap())
                .await
                .is_none()
        );
    }
}
