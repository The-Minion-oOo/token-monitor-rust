use super::{Client, Endpoint, get_json};
use crate::hub::fixed_ranges::read::{
    Manifest, NamedRange, Page, READ_MANIFEST_BYTES, READ_PAGE_BYTES, SessionPages, SessionReport,
};
use chrono::{DateTime, NaiveDate, Utc};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use tokio::sync::watch;

const WHEN_UNAVAILABLE: &str = "The Hub did not provide a complete session range.";
const SESSION_WAIT: Duration = Duration::from_secs(45);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SessionRequest {
    pub nonce: u64,
    pub device: String,
    pub revision: Arc<str>,
    pub observed: DateTime<Utc>,
    pub day: NaiveDate,
    pub projects: bool,
    pub range: NamedRange,
    pub titles: Option<u64>,
}

pub(crate) type SessionReply = (SessionRequest, Result<SessionReport, &'static str>);

pub(super) async fn receive(
    client: &Client,
    endpoint: &Endpoint,
    mut requests: watch::Receiver<Option<SessionRequest>>,
    replies: mpsc::Sender<SessionReply>,
    wake: &impl Fn(),
) {
    loop {
        // Keep at most one request in flight. A change to the selection or its
        // revision stops reading pages that can no longer be shown.
        let request = requests.borrow_and_update().clone();
        if let Some(request) = request {
            let result = tokio::select! {
                biased;
                change = requests.changed() => {
                    if change.is_err() {
                        return;
                    }
                    continue;
                }
                result = tokio::time::timeout(SESSION_WAIT, load(client, endpoint, &request)) =>
                    result.unwrap_or(Err("The Hub session request timed out.")),
            };
            if replies.send((request, result)).is_err() {
                return;
            }
            wake();
        }
        if requests.changed().await.is_err() {
            return;
        }
    }
}

async fn load(
    client: &Client,
    endpoint: &Endpoint,
    request: &SessionRequest,
) -> Result<SessionReport, &'static str> {
    let mut index_url = endpoint.resource(&["fixed-ranges"]);
    index_url
        .query_pairs_mut()
        .append_pair("deviceId", &request.device);
    let read_index = async || {
        let manifest: Manifest =
            get_json(client, endpoint, index_url.clone(), READ_MANIFEST_BYTES).await?;
        manifest
            .read(
                &request.revision,
                request.observed,
                request.day,
                request.projects,
                request.range,
            )
            .ok_or(WHEN_UNAVAILABLE)
    };
    let index = read_index().await?;
    let mut rows = SessionPages::default();
    let titles = index.keep_titles(request.titles);
    for number in index.pages() {
        let mut url = index_url.clone();
        url.query_pairs_mut()
            .append_pair("revision", &request.revision)
            .append_pair("page", &number.to_string());
        let page: Page = get_json(client, endpoint, url, READ_PAGE_BYTES).await?;
        rows.include(page, request.range, request.projects, titles)
            .ok_or(WHEN_UNAVAILABLE)?;
    }
    if read_index().await? != index {
        return Err(WHEN_UNAVAILABLE);
    }
    index.finish(rows).ok_or(WHEN_UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Query, extract::State, routing::get};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use tokio::sync::Notify;

    const REVISION: &str = "01234567-89ab-4def-8123-0123456789ab";
    const TIME: &str = "2026-12-13T17:00:00Z";

    #[derive(Default)]
    struct Gate {
        old_page: Notify,
        resume_old_page: Notify,
    }

    async fn fixture(
        State(gate): State<Arc<Gate>>,
        Query(query): Query<HashMap<String, String>>,
    ) -> Json<Value> {
        let old = query["deviceId"] == "old";
        if query.contains_key("page") {
            assert_eq!(query["revision"], REVISION);
            if old {
                gate.old_page.notify_one();
                gate.resume_old_page.notified().await;
            }
            return Json(json!({"rows": [["last7", "sessions", "claude:generated", {
                "client":"claude", "sessionId":"generated", "totalTokens": 7,
                "title":"Generated title", "preview":"Generated private preview"
            }]]}));
        }
        let total = if old { 42 } else { 129 };
        Json(json!({
            "revision": REVISION,
            "observedAt": TIME,
            "titleGeneration": 2,
            "ranges": {"last7": {"start":"2026-12-07","end":"2026-12-13",
                "totals":{"totalTokens":total},"sessions":1,"projects":0,"firstPage":0,"pageCount":1}}
        }))
    }

    fn request(device: &str, nonce: u64) -> SessionRequest {
        SessionRequest {
            nonce,
            device: device.to_owned(),
            revision: REVISION.into(),
            observed: TIME.parse().unwrap(),
            day: NaiveDate::from_ymd_opt(2026, 12, 13).unwrap(),
            projects: true,
            range: NamedRange::Last7,
            titles: (nonce == 1).then_some(2),
        }
    }

    #[tokio::test]
    async fn selecting_a_new_device_does_not_wait_for_an_old_page_or_show_its_title() {
        let gate = Arc::new(Gate::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "generated-key",
        )
        .unwrap();
        let router = Router::new()
            .route("/api/fixed-ranges", get(fixture))
            .with_state(gate.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (send, requests) = watch::channel(Some(request("old", 1)));
        let (reply, reports) = mpsc::channel();
        let wake = Arc::new(Notify::new());
        let notify = wake.clone();
        let worker = tokio::spawn(async move {
            let client = Client::builder().no_proxy().build().unwrap();
            receive(&client, &endpoint, requests, reply, &|| notify.notify_one()).await;
        });

        tokio::time::timeout(Duration::from_secs(5), gate.old_page.notified())
            .await
            .unwrap();
        send.send_replace(Some(request("new", 2)));
        tokio::time::timeout(Duration::from_secs(5), wake.notified())
            .await
            .unwrap();
        let (selection, report) = reports.try_recv().unwrap();
        assert_eq!(selection.device, "new");
        let report = report.unwrap();
        assert_eq!(report.total, 129);
        assert_eq!(report.rows.len(), 1);
        assert!(report.rows[0].title.is_none());
        gate.resume_old_page.notify_one();
        drop(send);
        worker.await.unwrap();
        assert!(reports.try_recv().is_err());
        server.abort();
    }

    #[tokio::test]
    async fn a_new_title_generation_requires_a_new_viewer_choice() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "generated-key",
        )
        .unwrap();
        let router = Router::new()
            .route("/api/fixed-ranges", get(fixture))
            .with_state(Arc::new(Gate::default()));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        let mut request = request("new", 2);
        request.titles = Some(1);
        let replaced = load(&client, &endpoint, &request).await.unwrap();
        assert_eq!(replaced.title_generation, Some(2));
        assert!(replaced.rows[0].title.is_none());
        request.titles = Some(2);
        let approved = load(&client, &endpoint, &request).await.unwrap();
        assert_eq!(approved.rows[0].title.as_deref(), Some("Generated title"));
        server.abort();
    }
}
