//! The phones that read this Hub, for the window. Only requests with the right secret count.

use super::listener::LocalAddress;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::USER_AGENT;
use axum::middleware::Next;
use axum::response::Response;
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio_stream::StreamExt;

/// What the Android app calls itself, before its version.
const APP: &str = "Token-Monitor-Android/";
/// A phone asks for a few things before it opens its stream, and again when it opens a new one.
const STAYS: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 10 });

pub(crate) struct Phone {
    pub(crate) connected: bool,
    pub(crate) at: DateTime<Utc>,
    /// The address of this Hub that it called last.
    pub(crate) called: Option<IpAddr>,
    /// How many addresses phones came from. A new phone has a new one.
    pub(crate) joined: usize,
}

/// This is only in memory.
#[derive(Clone, Default)]
pub(super) struct Phones(Arc<Mutex<Seen>>);

#[derive(Default)]
struct Seen {
    next: u64,
    /// Requests before this one came with an earlier secret.
    first: u64,
    streams: Vec<(u64, Option<IpAddr>)>,
    last: Option<(Instant, DateTime<Utc>, Option<IpAddr>)>,
    peers: HashSet<IpAddr>,
}

impl Phones {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets all phones, because the secret changed.
    pub(super) fn forget(&self) {
        let mut seen = self.seen();
        let next = seen.next;
        *seen = Seen {
            next,
            first: next,
            ..Seen::default()
        };
    }

    pub(super) fn latest(&self) -> Option<Phone> {
        let seen = self.seen();
        let (instant, at, called) = seen.last?;
        let stream = seen.streams.last();
        Some(Phone {
            connected: stream.is_some() || instant.elapsed() < STAYS,
            at: if stream.is_some() { Utc::now() } else { at },
            called: stream.map_or(called, |(_, called)| *called),
            joined: seen.peers.len(),
        })
    }
}

/// A stream that a phone reads. It ends with the connection.
struct Reading(Phones, u64);

impl Drop for Reading {
    fn drop(&mut self) {
        let mut seen = self.0.seen();
        if let Some(index) = seen.streams.iter().position(|(id, _)| *id == self.1) {
            let (_, called) = seen.streams.remove(index);
            seen.last = Some((Instant::now(), Utc::now(), called));
        }
    }
}

pub(super) async fn notice(
    State(phones): State<Phones>,
    ConnectInfo(address): ConnectInfo<LocalAddress>,
    request: Request,
    next: Next,
) -> Response {
    let agent = request.headers().get(USER_AGENT);
    let phone = agent.is_some_and(|agent| agent.as_bytes().starts_with(APP.as_bytes()));
    let path = request.uri().path();
    // Anyone can ask for the health of the Hub.
    if !phone || path == "/api/health" {
        return next.run(request).await;
    }
    let streams = path == "/api/stats/stream";
    let id = {
        let mut seen = phones.seen();
        seen.next += 1;
        seen.next - 1
    };
    let response = next.run(request).await;
    let mut seen = phones.seen();
    if !response.status().is_success() || id < seen.first {
        return response;
    }
    let called = address.0.map(|address| address.ip());
    seen.last = Some((Instant::now(), Utc::now(), called));
    seen.peers.extend(address.1.map(|peer| peer.ip()));
    if !streams {
        return response;
    }
    seen.streams.push((id, called));
    drop(seen);
    let reading = Reading(phones, id);
    response.map(|body| {
        Body::from_stream(body.into_data_stream().map(move |part| {
            let _ = &reading;
            part
        }))
    })
}
