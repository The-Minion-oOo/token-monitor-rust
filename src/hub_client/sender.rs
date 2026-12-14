use super::{Client, Endpoint, read_json};
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

pub(crate) const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
const MAX_ACK_BYTES: usize = 16 * 1024;
const MIN_BACKOFF: Duration = Duration::from_millis(750);
const MAX_BACKOFF: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Upload {
    pub device: Arc<str>,
    pub bytes: Bytes,
    pub expires: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum UploadStatus {
    #[default]
    Idle,
    Sending,
    Shared,
    Waiting,
    Rejected,
    Unauthorized,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ack {
    ok: bool,
    device_id: String,
}

pub(super) async fn run(
    client: &Client,
    endpoint: &Endpoint,
    mut requests: watch::Receiver<Option<Arc<Upload>>>,
    status: watch::Sender<UploadStatus>,
    wake: &impl Fn(),
) {
    let mut wait = MIN_BACKOFF;
    let mut latest = requests.borrow_and_update().clone();
    'uploads: loop {
        let Some(upload) = latest.as_ref().filter(|upload| upload.expires > Utc::now()) else {
            report(&status, UploadStatus::Idle, wake);
            if requests.changed().await.is_err() {
                return;
            }
            latest = requests.borrow_and_update().clone();
            wait = MIN_BACKOFF;
            continue;
        };
        report(&status, UploadStatus::Sending, wake);
        let sent = upload.clone();
        let sending = deliver(client, endpoint, &sent);
        tokio::pin!(sending);
        let result = loop {
            tokio::select! {
                biased;
                change = requests.changed() => {
                    if change.is_err() {
                        return;
                    }
                    latest = requests.borrow_and_update().clone();
                    if latest.is_none() {
                        continue 'uploads;
                    }
                }
                result = &mut sending => break result,
            }
        };
        report(&status, result, wake);
        if result == UploadStatus::Unauthorized {
            // Authentication cannot recover without replacing this connection.
            std::future::pending::<()>().await;
            return;
        }
        if result == UploadStatus::Waiting {
            let valid_for = (latest
                .as_ref()
                .map_or(sent.expires, |upload| upload.expires)
                - Utc::now())
            .to_std()
            .unwrap_or_default();
            let pause = wait.min(valid_for);
            // Do not accelerate retries when the collector produces updates.
            let delay = tokio::time::sleep(pause);
            tokio::pin!(delay);
            loop {
                tokio::select! {
                    _ = &mut delay => break,
                    change = requests.changed() => {
                        if change.is_err() {
                            return;
                        }
                        latest = requests.borrow_and_update().clone();
                        if latest.is_none() {
                            break;
                        }
                    }
                }
            }
            wait = (wait * 2).min(MAX_BACKOFF);
            continue;
        }
        if latest.as_ref() == Some(&sent) {
            if requests.changed().await.is_err() {
                return;
            }
            latest = requests.borrow_and_update().clone();
        }
        wait = MIN_BACKOFF;
    }
}

fn report(status: &watch::Sender<UploadStatus>, next: UploadStatus, wake: &impl Fn()) {
    if status.send_if_modified(|current| {
        if next == *current {
            return false;
        }
        *current = next;
        true
    }) {
        wake();
    }
}

async fn deliver(client: &Client, endpoint: &Endpoint, upload: &Upload) -> UploadStatus {
    let response = client
        .post(endpoint.resource(&["ingest"]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .header("x-token-monitor-response", "minimal")
        .timeout(SEND_TIMEOUT)
        .body(upload.bytes.clone())
        .send()
        .await;
    let Ok(mut response) = response else {
        return UploadStatus::Waiting;
    };
    match response.status() {
        StatusCode::OK => {
            let ack = read_json::<Ack>(&mut response, MAX_ACK_BYTES).await;
            if ack.is_ok_and(|ack| ack.ok && ack.device_id == upload.device.as_ref()) {
                UploadStatus::Shared
            } else {
                UploadStatus::Rejected
            }
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => UploadStatus::Unauthorized,
        status
            if status.is_server_error()
                || matches!(
                    status,
                    StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
                ) =>
        {
            UploadStatus::Waiting
        }
        _ => UploadStatus::Rejected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, response::IntoResponse, routing::post};
    use serde_json::{Value, json};
    use tokio::sync::mpsc;

    async fn fixture(
        State(hits): State<mpsc::Sender<u64>>,
        Json(summary): Json<Value>,
    ) -> impl IntoResponse {
        let count = summary["totalTokens"].as_u64().unwrap();
        hits.send(count).await.unwrap();
        let code = if count == 1 {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::OK
        };
        (
            code,
            Json(json!({"ok":true, "deviceId":"generated-sender"})),
        )
    }

    fn upload(count: u64) -> Option<Arc<Upload>> {
        Some(Arc::new(Upload {
            device: "generated-sender".into(),
            bytes: json!({"totalTokens":count}).to_string().into(),
            expires: Utc::now() + chrono::TimeDelta::seconds(15),
        }))
    }

    #[tokio::test]
    async fn retries_only_the_latest_observation_after_a_hub_failure() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "generated-secret",
        )
        .unwrap();
        let (hits, mut received) = mpsc::channel(4);
        let router = Router::new()
            .route("/api/ingest", post(fixture))
            .with_state(hits);
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (send, requests) = watch::channel(upload(1));
        let (report, mut status) = watch::channel(UploadStatus::Idle);
        let worker = tokio::spawn(async move {
            let client = Client::builder().no_proxy().build().unwrap();
            run(&client, &endpoint, requests, report, &|| ()).await;
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            status
                .wait_for(|status| *status == UploadStatus::Waiting)
                .await
                .unwrap();
            assert_eq!(received.recv().await, Some(1));
            send.send_replace(upload(2));
            send.send_replace(upload(3));
            assert_eq!(received.recv().await, Some(3));
            status
                .wait_for(|status| *status == UploadStatus::Shared)
                .await
                .unwrap();
        })
        .await
        .unwrap();
        drop(send);
        worker.await.unwrap();
        assert!(received.try_recv().is_err());
        server.abort();
    }
}
