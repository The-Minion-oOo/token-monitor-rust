use super::{Client, Endpoint, read_json};
use crate::hub::fixed_ranges::outbound::NamedUpload;
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

pub(crate) const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
const MAX_ACK_BYTES: usize = 16 * 1024;
const MIN_BACKOFF: Duration = Duration::from_millis(750);
const MAX_BACKOFF: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(PartialEq, Eq)]
pub(crate) struct Upload {
    pub device: Arc<str>,
    pub bytes: Bytes,
    pub expires: DateTime<Utc>,
    pub session_pages: SessionPages,
}

#[derive(Default, PartialEq, Eq)]
pub(crate) enum SessionPages {
    #[default]
    Disabled,
    Preparing,
    TooLarge,
    Ready(Arc<NamedUpload>),
}

impl SessionPages {
    fn revision(&self) -> Option<&str> {
        match self {
            Self::Ready(ranges) => Some(&ranges.revision),
            _ => None,
        }
    }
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
    SessionPreparing,
    SessionTooLarge,
    SessionShared,
    SessionUnavailable,
    SessionWaiting,
}

pub(super) async fn run(
    client: &Client,
    endpoint: &Endpoint,
    mut requests: watch::Receiver<Option<Arc<Upload>>>,
    status: watch::Sender<UploadStatus>,
    wake: &impl Fn(),
) {
    let mut wait = MIN_BACKOFF;
    let mut completed = None::<String>;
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
        let ingest = loop {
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
        let result = match ingest {
            Err(error) => error,
            Ok(ack) => match &sent.session_pages {
                SessionPages::Disabled => UploadStatus::Shared,
                SessionPages::Preparing => UploadStatus::SessionPreparing,
                SessionPages::TooLarge => UploadStatus::SessionTooLarge,
                SessionPages::Ready(ranges) => {
                    if ack["fixedRanges"] != 1 {
                        UploadStatus::SessionUnavailable
                    } else if completed.as_deref() == Some(&ranges.revision)
                        && ack
                            .get("fixedRangeRevision")
                            .is_none_or(|revision| revision == &ranges.revision)
                    {
                        UploadStatus::SessionShared
                    } else {
                        let range_send = send_pages(client, endpoint, &sent, ranges);
                        tokio::pin!(range_send);
                        loop {
                            if latest
                                .as_ref()
                                .and_then(|upload| upload.session_pages.revision())
                                != Some(&ranges.revision)
                            {
                                continue 'uploads;
                            }
                            tokio::select! {
                                biased;
                                change = requests.changed() => {
                                    if change.is_err() {
                                        return;
                                    }
                                    latest = requests.borrow_and_update().clone();
                                }
                                result = &mut range_send => {
                                    if result == UploadStatus::SessionShared {
                                        completed = Some(ranges.revision.clone());
                                    }
                                    break result;
                                }
                            }
                        }
                    }
                }
            },
        };
        report(&status, result, wake);
        if result == UploadStatus::Unauthorized {
            // Authentication cannot recover without replacing this connection.
            std::future::pending::<()>().await;
            return;
        }
        if matches!(result, UploadStatus::Waiting | UploadStatus::SessionWaiting) {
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

async fn deliver(
    client: &Client,
    endpoint: &Endpoint,
    upload: &Upload,
) -> Result<Value, UploadStatus> {
    let mut request = client
        .post(endpoint.resource(&["ingest"]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .header("x-token-monitor-response", "minimal")
        .timeout(SEND_TIMEOUT)
        .body(upload.bytes.clone());
    if upload.session_pages != SessionPages::Disabled {
        request = request.header("x-token-monitor-fixed-ranges", "1");
    }
    let mut response = request.send().await.map_err(|_| UploadStatus::Waiting)?;
    match response.status() {
        StatusCode::OK => {
            let ack = read_json::<Value>(&mut response, MAX_ACK_BYTES)
                .await
                .map_err(|_| UploadStatus::Rejected)?;
            if ack["ok"] == true && ack["deviceId"] == upload.device.as_ref() {
                return Ok(ack);
            }
            Err(UploadStatus::Rejected)
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(UploadStatus::Unauthorized),
        status if retryable(status) => Err(UploadStatus::Waiting),
        _ => Err(UploadStatus::Rejected),
    }
}

fn retryable(status: StatusCode) -> bool {
    status.is_server_error()
        || matches!(
            status,
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
        )
}

async fn send_pages(
    client: &Client,
    endpoint: &Endpoint,
    upload: &Upload,
    ranges: &NamedUpload,
) -> UploadStatus {
    let mut target = endpoint.resource(&["fixed-ranges"]);
    target
        .query_pairs_mut()
        .append_pair("deviceId", &upload.device);
    for page in &ranges.bodies {
        if Utc::now() >= upload.expires {
            return UploadStatus::SessionWaiting;
        }
        let response = client
            .put(target.clone())
            .header(AUTHORIZATION, endpoint.authorization.clone())
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .timeout(SEND_TIMEOUT)
            .body(page.clone())
            .send()
            .await;
        let Ok(mut response) = response else {
            return UploadStatus::SessionWaiting;
        };
        match response.status() {
            StatusCode::OK => match read_json::<Value>(&mut response, MAX_ACK_BYTES).await {
                Ok(ack) if ack["complete"] == true => return UploadStatus::SessionShared,
                Ok(ack) if ack["complete"] == false => (),
                _ => return UploadStatus::SessionWaiting,
            },
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return UploadStatus::Unauthorized,
            status if retryable(status) => return UploadStatus::SessionWaiting,
            _ => return UploadStatus::SessionUnavailable,
        }
    }
    UploadStatus::SessionUnavailable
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
            session_pages: SessionPages::Disabled,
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
