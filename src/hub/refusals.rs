//! Slows down whoever tries one secret after another. The right secret never waits.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// So many are answered at once, because a paired device can still have the earlier secret.
const FREE: u32 = 5;
const STEP: Duration = Duration::from_millis(100);
const LONGEST: Duration = Duration::from_secs(2);
/// Without a wrong secret for this long, the count starts again.
const FORGET: Duration = Duration::from_secs(60);

/// How many wrong secrets came in a row, and when the last one did.
#[derive(Default)]
pub(super) struct Refusals(Mutex<Option<(u32, Instant)>>);

impl Refusals {
    fn wait(&self) -> Duration {
        let now = Instant::now();
        let mut last = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        let recent = last.filter(|(_, at)| now.duration_since(*at) < FORGET);
        let count = recent.map_or(0, |(count, _)| count).saturating_add(1);
        *last = Some((count, now));
        let Some(more) = count.checked_sub(FREE + 1) else {
            return Duration::ZERO;
        };
        (STEP * (1 << more.min(5))).min(LONGEST)
    }
}

pub(super) async fn slow(
    State(refusals): State<Arc<Refusals>>,
    request: Request,
    next: Next,
) -> Response {
    let response = next.run(request).await;
    if response.status() == StatusCode::UNAUTHORIZED {
        tokio::time::sleep(refusals.wait()).await;
    }
    response
}
