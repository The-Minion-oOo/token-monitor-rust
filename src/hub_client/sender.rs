use super::titles::{self, Intent, Outcome};
use super::{Client, Endpoint, read_json};
use crate::hub::fixed_ranges::outbound::{RangeUpload, SessionUploads};
use crate::hub::fixed_ranges::read::READ_MANIFEST_BYTES;
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;

pub(super) const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
const MAX_ACK_BYTES: usize = 16 * 1024;
const MIN_BACKOFF: Duration = Duration::from_millis(750);
const MAX_BACKOFF: Duration = Duration::from_secs(20);
const MAX_REJECTED_BACKOFF: Duration = Duration::from_secs(60);
const SEND_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(PartialEq, Eq)]
pub(super) struct Upload {
    pub device: Arc<str>,
    pub bytes: Bytes,
    pub daily_bytes: Option<Bytes>,
    /// The same without the sessions beside the totals, for a Hub that doesn't add titles to them.
    pub daily_without_live: Option<Bytes>,
    pub expires: DateTime<Utc>,
    pub session_pages: SessionPages,
    pub titles: Option<TitleOffer>,
    pub arrived: Arrived,
}

impl Upload {
    /// The summary that says how many sessions are only in the pages.
    fn counted(&self, adds_titles: bool) -> Option<&Bytes> {
        let plain = self.daily_without_live.as_ref().filter(|_| !adds_titles);
        plain.or(self.daily_bytes.as_ref())
    }
}

/// Whether the Hub has taken the summary. It says nothing about what is in it.
#[derive(Clone, Default)]
pub(super) struct Arrived(Arc<AtomicBool>);

impl Arrived {
    pub(super) fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl PartialEq for Arrived {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Arrived {}

#[derive(PartialEq, Eq)]
pub(super) struct TitleOffer {
    pub owner: Arc<str>,
    pub claims: bool,
    pub plans: SessionUploads,
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum SessionPages {
    #[default]
    Disabled,
    Preparing,
    TooLarge,
    Ready(SessionUploads),
}

impl SessionPages {
    fn revisions(&self) -> (Option<&str>, Option<&str>) {
        match self {
            Self::Ready(ranges) => (
                ranges.named.as_ref().map(|upload| upload.revision.as_str()),
                ranges.daily.as_ref().map(|upload| upload.revision.as_str()),
            ),
            _ => (None, None),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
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
    DailySessionsShared,
    SessionUnavailable,
    SessionWaiting,
    TitlesShared,
    TitlesWaiting,
    /// The Hub turned session titles off, so it has the plain summary.
    TitlesOff,
    TitleOwnerChanged(Arc<str>),
}

struct Completed {
    preferred: String,
    actual: String,
    daily: bool,
}

struct Metadata {
    ack: Value,
    decorated: bool,
}

#[derive(Default)]
struct Binding {
    mode: Option<(Arc<str>, u64)>,
    salt: Option<uuid::Uuid>,
    revisions: (Option<String>, Option<String>),
}

impl Binding {
    fn choose(&mut self, mode: Option<(Arc<str>, u64)>, plans: &SessionUploads) {
        let named = plans.named.as_ref().map(|plan| plan.revision.as_str());
        let daily = plans.daily.as_ref().map(|plan| plan.revision.as_str());
        if self.mode != mode
            || (self.salt.is_some()
                && (self.revisions.0.as_deref(), self.revisions.1.as_deref()) != (named, daily))
        {
            // A replaced revision cannot be reused for the same observation.
            self.salt = Some(uuid::Uuid::new_v4());
            self.mode = mode;
            self.revisions = (named.map(str::to_owned), daily.map(str::to_owned));
        }
    }
}

pub(super) async fn run(
    client: &Client,
    endpoint: &Endpoint,
    mut requests: watch::Receiver<Option<Arc<Upload>>>,
    status: watch::Sender<UploadStatus>,
    wake: &impl Fn(),
) {
    let mut wait = MIN_BACKOFF;
    let mut completed = None;
    let mut binding = Binding::default();
    let mut supports_daily = false;
    let mut adds_titles = false;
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
        let counted = sent.counted(adds_titles).filter(|_| supports_daily);
        let decorated = counted.is_some();
        let sending = deliver(client, endpoint, &sent, counted);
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
            Ok(ack) => {
                sent.arrived.set();
                supports_daily = ack["dailySessionRanges"] == 1;
                adds_titles = ack["liveSessionTitles"] == 1;
                match &sent.session_pages {
                    SessionPages::Disabled => UploadStatus::Shared,
                    SessionPages::Preparing => UploadStatus::SessionPreparing,
                    SessionPages::TooLarge => UploadStatus::SessionTooLarge,
                    SessionPages::Ready(ranges) => {
                        let revisions = sent.session_pages.revisions();
                        let range_send = publish_observation(
                            client,
                            endpoint,
                            &sent,
                            ranges,
                            Metadata { ack, decorated },
                            &mut completed,
                            &mut binding,
                        );
                        tokio::pin!(range_send);
                        loop {
                            if latest.as_ref().is_none_or(|upload| {
                                upload.session_pages.revisions() != revisions
                                    || title_identity(upload) != title_identity(&sent)
                            }) {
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
                                result = &mut range_send => break result,
                            }
                        }
                    }
                }
            }
        };
        report(&status, result.clone(), wake);
        if matches!(
            result,
            UploadStatus::Waiting
                | UploadStatus::Rejected
                | UploadStatus::Unauthorized
                | UploadStatus::SessionWaiting
                | UploadStatus::TitlesWaiting
        ) {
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
            wait = match result {
                // The secret can be right again once the Hub is set up anew.
                UploadStatus::Unauthorized => MAX_REJECTED_BACKOFF,
                UploadStatus::Rejected => (wait * 2).min(MAX_REJECTED_BACKOFF),
                _ => (wait * 2).min(MAX_BACKOFF),
            };
            continue;
        }
        if let Some(same) = latest.as_ref().filter(|upload| **upload == sent) {
            if sent.arrived.get() {
                same.arrived.set();
            }
            if requests.changed().await.is_err() {
                return;
            }
            latest = requests.borrow_and_update().clone();
        }
        wait = MIN_BACKOFF;
    }
}

fn title_identity(upload: &Upload) -> Option<(&str, Option<&str>, Option<&str>)> {
    let offer = upload.titles.as_ref()?;
    Some((
        &offer.owner,
        offer
            .plans
            .named
            .as_ref()
            .map(|plan| plan.revision.as_str()),
        offer
            .plans
            .daily
            .as_ref()
            .map(|plan| plan.revision.as_str()),
    ))
}

async fn publish_observation(
    client: &Client,
    endpoint: &Endpoint,
    upload: &Upload,
    plain: &SessionUploads,
    metadata: Metadata,
    completed: &mut Option<Completed>,
    binding: &mut Binding,
) -> UploadStatus {
    let mut refused = false;
    let mode = if let Some(titles) = upload
        .titles
        .as_ref()
        .filter(|_| metadata.ack["fixedRanges"] == 1)
    {
        match titles::policy(
            client,
            endpoint,
            &upload.device,
            &titles.owner,
            if titles.claims {
                Intent::Claim
            } else {
                Intent::Renew
            },
        )
        .await
        {
            Outcome::Granted(generation) => Some((titles.owner.clone(), generation)),
            Outcome::OwnerChanged => return UploadStatus::TitleOwnerChanged(titles.owner.clone()),
            outcome => {
                refused = outcome == Outcome::Unsupported;
                None
            }
        }
    } else {
        None
    };
    let generation = mode.as_ref().map(|(_, generation)| *generation);
    let selected = upload
        .titles
        .as_ref()
        .filter(|_| generation.is_some())
        .map_or(plain, |titles| &titles.plans);
    binding.choose(mode, selected);
    let bound;
    let plans = if let Some(salt) = binding.salt {
        bound = selected.bind(salt, generation);
        let Some(plans) = &bound else {
            return UploadStatus::SessionUnavailable;
        };
        plans
    } else {
        selected
    };
    let result = publish_ranges(
        client, endpoint, upload, plans, metadata, completed, generation,
    )
    .await;
    if upload.titles.is_some()
        && generation.is_none()
        && matches!(
            result,
            UploadStatus::DailySessionsShared | UploadStatus::SessionShared
        )
    {
        return if refused {
            UploadStatus::TitlesOff
        } else {
            UploadStatus::TitlesWaiting
        };
    }
    result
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

pub(super) async fn deliver(
    client: &Client,
    endpoint: &Endpoint,
    upload: &Upload,
    counted: Option<&Bytes>,
) -> Result<Value, UploadStatus> {
    let bytes = counted.unwrap_or(&upload.bytes);
    let post = |bytes: Bytes| {
        let mut request = client
            .post(endpoint.resource(&["ingest"]))
            .header(AUTHORIZATION, endpoint.authorization.clone())
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .header("x-token-monitor-response", "minimal")
            .timeout(SEND_TIMEOUT)
            .body(bytes);
        // Without the header a Hub keeps the pages, because Javis's app leaves it out until it
        // knows them.
        let pages = upload.session_pages != SessionPages::Disabled;
        request = request.header(
            "x-token-monitor-fixed-ranges",
            if pages { "1" } else { "0" },
        );
        request.send()
    };
    let mut bytes = endpoint.upload_limit.fit(bytes.clone());
    let sent = post(bytes.clone()).await;
    let mut response = sent.map_err(|_| UploadStatus::Waiting)?;
    // Without days nothing can be left out, so this ends.
    while response.status() == StatusCode::PAYLOAD_TOO_LARGE
        && let Some(smaller) = endpoint.upload_limit.refused(&bytes)
    {
        bytes = smaller;
        let sent = post(bytes.clone()).await;
        response = sent.map_err(|_| UploadStatus::Waiting)?;
    }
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
        StatusCode::UNAUTHORIZED => Err(UploadStatus::Unauthorized),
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

enum Pages {
    Complete,
    TryNamed,
    Failed(UploadStatus),
}

async fn publish_ranges(
    client: &Client,
    endpoint: &Endpoint,
    upload: &Upload,
    ranges: &SessionUploads,
    Metadata { ack, decorated }: Metadata,
    completed: &mut Option<Completed>,
    generation: Option<u64>,
) -> UploadStatus {
    let selected = if ack["fixedRanges"] != 1 {
        None
    } else if ack["dailySessionRanges"] == 1
        && let Some(daily) = &ranges.daily
    {
        Some((daily, true))
    } else {
        ranges.named.as_ref().map(|named| (named, false))
    };
    let outcome = if let Some((preferred, daily)) = selected {
        if let Some(confirmed) = completed.as_ref().filter(|confirmed| {
            confirmed.preferred == preferred.revision && confirms_revision(&ack, &confirmed.actual)
        }) {
            shared_status(confirmed.daily)
        } else {
            let preferred_result = send_pages(client, endpoint, upload, preferred).await;
            let (actual, daily, result) = match (preferred_result, daily, &ranges.named) {
                (Pages::TryNamed, true, Some(named)) => (
                    named,
                    false,
                    send_pages(client, endpoint, upload, named).await,
                ),
                (result, _, _) => (preferred, daily, result),
            };
            match result {
                Pages::Complete => {
                    *completed = Some(Completed {
                        preferred: preferred.revision.clone(),
                        actual: actual.revision.clone(),
                        daily,
                    });
                    shared_status(daily)
                }
                Pages::TryNamed => UploadStatus::SessionUnavailable,
                Pages::Failed(status) => status,
            }
        }
    } else {
        UploadStatus::SessionUnavailable
    };
    let counted = upload
        .counted(ack["liveSessionTitles"] == 1)
        .filter(|_| outcome == UploadStatus::DailySessionsShared);
    let settled = matches!(
        outcome,
        UploadStatus::DailySessionsShared
            | UploadStatus::SessionShared
            | UploadStatus::SessionUnavailable
    );
    if settled && decorated != counted.is_some() {
        match deliver(client, endpoint, upload, counted).await {
            Ok(ack) => {
                let published = matches!(
                    outcome,
                    UploadStatus::DailySessionsShared | UploadStatus::SessionShared
                );
                if published
                    && completed
                        .as_ref()
                        .is_some_and(|result| !confirms_revision(&ack, &result.actual))
                {
                    *completed = None;
                    return UploadStatus::SessionWaiting;
                }
            }
            Err(UploadStatus::Waiting) => return UploadStatus::SessionWaiting,
            Err(error) => return error,
        }
    }
    if let Some(generation) = generation
        && matches!(
            outcome,
            UploadStatus::DailySessionsShared | UploadStatus::SessionShared
        )
        && let Some(confirmed) = completed.as_ref()
    {
        return if confirm_titles(client, endpoint, upload, confirmed, generation).await {
            UploadStatus::TitlesShared
        } else {
            UploadStatus::TitlesWaiting
        };
    }
    outcome
}

async fn confirm_titles(
    client: &Client,
    endpoint: &Endpoint,
    upload: &Upload,
    completed: &Completed,
    generation: u64,
) -> bool {
    let mut url = endpoint.resource(&["fixed-ranges"]);
    url.query_pairs_mut()
        .append_pair("deviceId", &upload.device);
    if completed.daily {
        url.query_pairs_mut().append_pair("daily", "1");
    }
    let response = client
        .get(url)
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .timeout(SEND_TIMEOUT)
        .send()
        .await;
    let Ok(mut response) = response else {
        return false;
    };
    response.status() == StatusCode::OK
        && read_json::<Value>(&mut response, READ_MANIFEST_BYTES)
            .await
            .is_ok_and(|body| {
                body["revision"] == completed.actual && body["titleGeneration"] == generation
            })
}

fn confirms_revision(ack: &Value, revision: &str) -> bool {
    ack.get("fixedRangeRevision")
        .is_none_or(|reported| reported.as_str() == Some(revision))
}

fn shared_status(daily: bool) -> UploadStatus {
    if daily {
        UploadStatus::DailySessionsShared
    } else {
        UploadStatus::SessionShared
    }
}

async fn send_pages(
    client: &Client,
    endpoint: &Endpoint,
    upload: &Upload,
    ranges: &RangeUpload,
) -> Pages {
    let mut target = endpoint.resource(&["fixed-ranges"]);
    target
        .query_pairs_mut()
        .append_pair("deviceId", &upload.device);
    for page in &ranges.bodies {
        if Utc::now() >= upload.expires {
            return Pages::Failed(UploadStatus::SessionWaiting);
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
            return Pages::Failed(UploadStatus::SessionWaiting);
        };
        match response.status() {
            StatusCode::OK => match read_json::<Value>(&mut response, MAX_ACK_BYTES).await {
                Ok(ack) if ack["complete"] == true => return Pages::Complete,
                Ok(ack) if ack["complete"] == false => (),
                _ => return Pages::Failed(UploadStatus::SessionWaiting),
            },
            StatusCode::UNAUTHORIZED => return Pages::Failed(UploadStatus::Unauthorized),
            status if retryable(status) || status == StatusCode::FORBIDDEN => {
                return Pages::Failed(UploadStatus::SessionWaiting);
            }
            StatusCode::BAD_REQUEST
            | StatusCode::NOT_FOUND
            | StatusCode::METHOD_NOT_ALLOWED
            | StatusCode::CONFLICT
            | StatusCode::PAYLOAD_TOO_LARGE => return Pages::TryNamed,
            _ => return Pages::Failed(UploadStatus::SessionUnavailable),
        }
    }
    Pages::Failed(UploadStatus::SessionUnavailable)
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
            daily_without_live: None,
            daily_bytes: None,
            expires: Utc::now() + chrono::TimeDelta::seconds(15),
            session_pages: SessionPages::Disabled,
            titles: None,
            arrived: Default::default(),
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

    #[tokio::test]
    async fn a_hub_that_refuses_a_large_update_gets_fewer_days_from_then_on() {
        let (address, mut received) = crate::hub_wire::small_hub(1024 * 1024).await;
        let endpoint = Endpoint::new(&address, "generated-secret").unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let mut large = Arc::into_inner(upload(1).unwrap()).unwrap();
        let update = crate::hub_wire::large_update("generated-sender");
        large.bytes = update.to_string().into();
        for _ in 0..2 {
            assert!(deliver(&client, &endpoint, &large, None).await.is_ok());
        }
        let first = received.recv().await.unwrap();
        assert_eq!(first, (large.bytes.len(), 366));
        let smaller = received.recv().await.unwrap();
        assert!(smaller.0 <= 1024 * 1024 && (31..366).contains(&smaller.1));
        assert_eq!(received.try_recv(), Ok(smaller));
        assert!(received.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_rejected_upload_is_tried_again_without_new_usage() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let endpoint = Endpoint::new(&address, "generated-secret").unwrap();
        let (hits, mut received) = mpsc::channel(4);
        let ingest = move || {
            let hits = hits.clone();
            async move {
                let first = hits.capacity() == hits.max_capacity();
                hits.send(()).await.unwrap();
                let code = if first {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::OK
                };
                (
                    code,
                    Json(json!({"ok":true, "deviceId":"generated-sender"})),
                )
            }
        };
        let router = Router::new().route("/api/ingest", post(ingest));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let first = upload(1);
        let arrived = first.as_ref().unwrap().arrived.clone();
        let (_send, requests) = watch::channel(first);
        let (report, mut status) = watch::channel(UploadStatus::Idle);
        let worker = tokio::spawn(async move {
            let client = Client::builder().no_proxy().build().unwrap();
            run(&client, &endpoint, requests, report, &|| ()).await;
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            for expected in [UploadStatus::Rejected, UploadStatus::Shared] {
                let taken = expected == UploadStatus::Shared;
                status.wait_for(|status| *status == expected).await.unwrap();
                assert_eq!(arrived.get(), taken);
            }
        })
        .await
        .unwrap();
        for _ in 0..2 {
            received.try_recv().unwrap();
        }
        assert!(received.try_recv().is_err());
        worker.abort();
        server.abort();
    }

    #[tokio::test]
    async fn a_hub_with_titles_off_gets_the_plain_summary_once() {
        use axum::routing::{get, put};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let endpoint = Endpoint::new(&address, "generated-secret").unwrap();
        let (hits, mut received) = mpsc::channel(8);
        let pages = hits.clone();
        let router = Router::new()
            .route(
                "/api/ingest",
                post(move || {
                    let hits = hits.clone();
                    async move {
                        hits.send("summary".to_owned()).await.unwrap();
                        Json(json!({
                            "ok": true, "deviceId": "generated-sender", "fixedRanges": 1,
                        }))
                    }
                }),
            )
            .route(
                "/api/sync/content",
                get(|| async {
                    Json(json!({
                        "ok": true, "version": 1, "sharedSettings": true,
                        "sessionTitles": {"enabled": false, "scopedCleanup": true},
                    }))
                }),
            )
            .route(
                "/api/fixed-ranges",
                put(move |body: String| {
                    let pages = pages.clone();
                    async move {
                        pages.send(body).await.unwrap();
                        Json(json!({"complete": true}))
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let plans = |body: &'static str| SessionUploads {
            named: Some(RangeUpload {
                revision: body.into(),
                bodies: vec![Bytes::from_static(body.as_bytes())],
            }),
            daily: None,
            omitted: [0, 0],
        };
        let (_send, requests) = watch::channel(Some(Arc::new(Upload {
            device: "generated-sender".into(),
            bytes: Bytes::from_static(b"{}"),
            daily_without_live: None,
            daily_bytes: None,
            expires: Utc::now() + chrono::TimeDelta::seconds(15),
            session_pages: SessionPages::Ready(plans("plain")),
            titles: Some(TitleOffer {
                owner: "generated-owner".into(),
                claims: false,
                plans: plans("titled"),
            }),
            arrived: Default::default(),
        })));
        let (report, mut status) = watch::channel(UploadStatus::Idle);
        let worker = tokio::spawn(async move {
            let client = Client::builder().no_proxy().build().unwrap();
            run(&client, &endpoint, requests, report, &|| ()).await;
        });
        tokio::time::timeout(
            Duration::from_secs(5),
            status.wait_for(|status| *status == UploadStatus::TitlesOff),
        )
        .await
        .unwrap()
        .unwrap();
        // Two retries would have fitted here.
        tokio::time::sleep(MIN_BACKOFF * 4).await;
        assert_eq!(received.try_recv().unwrap(), "summary");
        assert_eq!(received.try_recv().unwrap(), "plain");
        assert!(received.try_recv().is_err());
        worker.abort();
        server.abort();
    }

    #[tokio::test]
    async fn a_proxy_that_refuses_an_upload_does_not_end_sharing() {
        use axum::routing::put;
        use std::sync::atomic::{AtomicBool, Ordering};
        // The first upload and the first page meet a proxy that answers for the Hub.
        let [first, first_page] = [(); 2].map(|()| Arc::new(AtomicBool::new(true)));
        let answer = |first: Arc<AtomicBool>, body: Value| async move {
            if first.swap(false, Ordering::Relaxed) {
                StatusCode::FORBIDDEN.into_response()
            } else {
                Json(body).into_response()
            }
        };
        let ack = json!({"ok": true, "deviceId": "generated-sender", "fixedRanges": 1});
        let router = Router::new()
            .route(
                "/api/ingest",
                post(move || answer(first.clone(), ack.clone())),
            )
            .route(
                "/api/fixed-ranges",
                put(move || answer(first_page.clone(), json!({"complete": true}))),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "generated-secret",
        )
        .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut offer = Arc::into_inner(upload(1).unwrap()).unwrap();
        offer.session_pages = SessionPages::Ready(SessionUploads {
            named: Some(RangeUpload {
                revision: "named".into(),
                bodies: vec![Bytes::from_static(b"{}")],
            }),
            daily: None,
            omitted: [0, 0],
        });
        let (_send, requests) = watch::channel(Some(Arc::new(offer)));
        let (report, mut status) = watch::channel(UploadStatus::Idle);
        let worker = tokio::spawn(async move {
            let client = Client::builder().no_proxy().build().unwrap();
            run(&client, &endpoint, requests, report, &|| ()).await;
        });
        for expected in [
            UploadStatus::Rejected,
            UploadStatus::SessionWaiting,
            UploadStatus::SessionShared,
        ] {
            tokio::time::timeout(
                Duration::from_secs(5),
                status.wait_for(|status| *status == expected),
            )
            .await
            .unwrap()
            .unwrap();
        }
        worker.abort();
        server.abort();
    }

    async fn fallback_page(
        State(hits): State<mpsc::Sender<&'static str>>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        let daily = body["ranges"].get("2026-12-14").is_some();
        hits.send(if daily { "daily" } else { "named" })
            .await
            .unwrap();
        (
            if daily {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::OK
            },
            Json(json!({"complete": !daily})),
        )
    }

    async fn fallback_ingest(
        State(hits): State<mpsc::Sender<&'static str>>,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        assert!(body.get("sessionDetailsOmitted").is_none());
        hits.send("clear-counts").await.unwrap();
        Json(
            json!({"ok":true, "deviceId":"generated-sender", "fixedRanges":1,
            "dailySessionRanges":1, "fixedRangeRevision":"named"}),
        )
    }

    #[tokio::test]
    async fn rejected_daily_pages_fall_back_and_clear_omissions_without_repeating_uploads() {
        use axum::routing::put;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "generated-secret",
        )
        .unwrap();
        let (hits, mut received) = mpsc::channel(4);
        let router = Router::new()
            .route("/api/ingest", post(fallback_ingest))
            .route("/api/fixed-ranges", put(fallback_page))
            .with_state(hits);
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        let ranges = SessionUploads {
            named: Some(RangeUpload {
                revision: "named".into(),
                bodies: vec![Bytes::from_static(br#"{"ranges":{"last7":{}}}"#)],
            }),
            daily: Some(RangeUpload {
                revision: "daily".into(),
                bodies: vec![Bytes::from_static(br#"{"ranges":{"2026-12-14":{}}}"#)],
            }),
            omitted: [1, 1],
        };
        let upload = Upload {
            device: "generated-sender".into(),
            bytes: Bytes::from_static(b"{}"),
            daily_without_live: None,
            daily_bytes: Some(Bytes::from_static(
                br#"{"sessionDetailsOmitted":{"today":1,"month":1}}"#,
            )),
            expires: Utc::now() + chrono::TimeDelta::seconds(15),
            session_pages: SessionPages::Preparing,
            titles: None,
            arrived: Default::default(),
        };
        let mut completed = None;
        let first = publish_ranges(
            &client,
            &endpoint,
            &upload,
            &ranges,
            Metadata {
                ack: json!({"fixedRanges":1,"dailySessionRanges":1,"fixedRangeRevision":null}),
                decorated: true,
            },
            &mut completed,
            None,
        )
        .await;
        assert_eq!(first, UploadStatus::SessionShared);
        assert_eq!(received.try_recv().unwrap(), "daily");
        assert_eq!(received.try_recv().unwrap(), "named");
        assert_eq!(received.try_recv().unwrap(), "clear-counts");
        let duplicate = publish_ranges(
            &client,
            &endpoint,
            &upload,
            &ranges,
            Metadata {
                ack: json!({"fixedRanges":1,"dailySessionRanges":1,"fixedRangeRevision":"named"}),
                decorated: false,
            },
            &mut completed,
            None,
        )
        .await;
        assert_eq!(duplicate, UploadStatus::SessionShared);
        assert!(received.try_recv().is_err());
        server.abort();
    }

    #[tokio::test]
    async fn a_missing_revision_in_the_metadata_ack_retries_the_publication() {
        use axum::routing::put;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "generated-secret",
        )
        .unwrap();
        let router = Router::new()
            .route(
                "/api/fixed-ranges",
                put(|| async { Json(json!({"complete":true})) }),
            )
            .route(
                "/api/ingest",
                post(|| async {
                    Json(json!({
                        "ok": true, "deviceId": "generated-sender", "fixedRanges": 1,
                        "dailySessionRanges": 1, "fixedRangeRevision": null,
                    }))
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        let ranges = SessionUploads {
            named: None,
            daily: Some(RangeUpload {
                revision: "daily".into(),
                bodies: vec![Bytes::from_static(b"{}")],
            }),
            omitted: [1, 1],
        };
        let upload = Upload {
            device: "generated-sender".into(),
            bytes: Bytes::from_static(b"{}"),
            daily_without_live: None,
            daily_bytes: Some(Bytes::from_static(
                br#"{"sessionDetailsOmitted":{"today":1}}"#,
            )),
            expires: Utc::now() + chrono::TimeDelta::seconds(15),
            session_pages: SessionPages::Preparing,
            titles: None,
            arrived: Default::default(),
        };
        let mut completed = None;
        let result = publish_ranges(
            &client,
            &endpoint,
            &upload,
            &ranges,
            Metadata {
                ack: json!({"fixedRanges":1,"dailySessionRanges":1}),
                decorated: false,
            },
            &mut completed,
            None,
        )
        .await;
        assert_eq!(result, UploadStatus::SessionWaiting);
        assert!(completed.is_none());
        server.abort();
    }
}
