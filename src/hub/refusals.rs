//! Slows down whoever tries one secret after another. The right secret never waits.

use super::reply;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Semaphore};
use tokio::time::Instant;

/// So many are answered at once, because a paired device can still have the earlier secret.
const FREE: u32 = 5;
const STEP: Duration = Duration::from_millis(100);
const LONGEST: Duration = Duration::from_secs(2);
/// Without a wrong secret for this long, the count starts again.
const FORGET: Duration = Duration::from_secs(60);
/// So many answers wait for each other. The last one still leaves before a client gives up.
const WAITING: usize = 5;

pub(super) struct Refusals {
    /// How many wrong secrets came in a row, and when the last one did. Whoever holds this leaves
    /// next, so that several at once gain nothing.
    last: Mutex<Option<(u32, Instant)>>,
    places: Semaphore,
}

impl Default for Refusals {
    fn default() -> Self {
        Self {
            last: Mutex::default(),
            places: Semaphore::new(WAITING),
        }
    }
}

impl Refusals {
    /// Returns when the answer may leave, or false at once when too many wait.
    async fn leave(&self) -> bool {
        let Ok(_place) = self.places.try_acquire() else {
            return false;
        };
        let mut last = self.last.lock().await;
        let now = Instant::now();
        let recent = last.filter(|(_, at)| now.duration_since(*at) < FORGET);
        let count = recent.map_or(0, |(count, _)| count).saturating_add(1);
        *last = Some((count, now));
        if let Some(more) = count.checked_sub(FREE + 1) {
            tokio::time::sleep((STEP * (1 << more.min(5))).min(LONGEST)).await;
        }
        true
    }
}

pub(super) async fn slow(
    State(refusals): State<Arc<Refusals>>,
    request: Request,
    next: Next,
) -> Response {
    let response = next.run(request).await;
    if response.status() == StatusCode::UNAUTHORIZED && !refusals.leave().await {
        return reply(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "too_many_wrong_secrets"}),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wrong_secrets_at_the_same_time_wait_for_each_other() {
        let refusals = Arc::new(Refusals::default());
        for _ in 0..FREE {
            assert!(refusals.leave().await);
        }
        let start = Instant::now();
        let mut guesses = tokio::task::JoinSet::new();
        for _ in 0..WAITING + 3 {
            let refusals = refusals.clone();
            guesses.spawn(async move { (refusals.leave().await, start.elapsed()) });
        }
        let mut left = Vec::new();
        while let Some(guess) = guesses.join_next().await {
            left.push(guess.unwrap());
        }
        let (waited, refused): (Vec<_>, Vec<_>) = left.into_iter().partition(|(left, _)| *left);
        assert_eq!((waited.len(), refused.len()), (WAITING, 3));
        assert!(refused.iter().all(|(_, after)| *after < STEP));
        // Each one waits after the one before it, and longer: 0.1, 0.2, 0.4, 0.8 and 1.6 seconds.
        for (index, (_, after)) in waited.iter().enumerate() {
            assert!(*after >= STEP * ((2 << index) - 1), "{index}: {after:?}");
        }
        // The places are free again.
        assert_eq!(refusals.places.available_permits(), WAITING);
    }
}
