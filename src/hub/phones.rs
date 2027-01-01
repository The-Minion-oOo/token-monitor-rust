//! The phones that read this Hub, for the window. Only requests with the right secret count.

use super::listener::LocalAddress;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::USER_AGENT;
use axum::middleware::Next;
use axum::response::Response;
use chrono::{DateTime, Utc};
use std::collections::{BTreeSet, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio_stream::StreamExt;

/// What the Android app calls itself, before its version.
const APP: &str = "Token-Monitor-Android/";
/// A random label that the app made for this Hub. Apps before it send none. It gives no access.
const LABEL: &str = "x-token-monitor-phone";
/// A new phone past this many is no longer told from the others.
const KNOWN: usize = 256;
/// A phone asks for a few things before it opens its stream, and again when it opens a new one.
const STAYS: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 10 });

pub(crate) struct Phone {
    pub(crate) connected: bool,
    /// How many phones read now. Those without a label count as one.
    pub(crate) count: usize,
    pub(crate) at: DateTime<Utc>,
    /// The address of this Hub that it called last.
    pub(crate) called: Option<IpAddr>,
    /// How many phones came. One without a label is told by its address.
    pub(crate) joined: usize,
}

/// This is only in memory.
#[derive(Clone, Default)]
pub(super) struct Phones(Arc<Mutex<Seen>>);

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Who {
    Label(u128),
    Address(Option<IpAddr>),
}

impl Who {
    fn of(request: &Request, peer: Option<IpAddr>) -> Self {
        let label = request.headers().get(LABEL).map(|label| label.as_bytes());
        let proper = |label: &&[u8]| {
            label.len() == 32 && (label.iter()).all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let label = label.filter(proper).and_then(|label| {
            let label = std::str::from_utf8(label).ok()?;
            u128::from_str_radix(label, 16).ok()
        });
        label.map_or(Self::Address(peer), Self::Label)
    }
}

#[derive(Default)]
struct Seen {
    next: u64,
    /// Requests before this one came with an earlier secret.
    first: u64,
    streams: Vec<(u64, Option<IpAddr>, Who)>,
    last: Option<(Instant, DateTime<Utc>, Option<IpAddr>)>,
    known: HashSet<Who>,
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
        // One phone can have an old stream in the network that it left.
        let reading: BTreeSet<_> = (seen.streams.iter())
            .map(|(.., who)| match who {
                Who::Label(_) => *who,
                Who::Address(_) => Who::Address(None),
            })
            .collect();
        Some(Phone {
            connected: stream.is_some() || instant.elapsed() < STAYS,
            count: reading.len().max(1),
            at: if stream.is_some() { Utc::now() } else { at },
            called: stream.map_or(called, |(_, called, _)| *called),
            joined: seen.known.len(),
        })
    }
}

/// A stream that a phone reads. It ends with the connection.
struct Reading(Phones, u64);

impl Drop for Reading {
    fn drop(&mut self) {
        let mut seen = self.0.seen();
        if let Some(index) = seen.streams.iter().position(|(id, ..)| *id == self.1) {
            let (_, called, _) = seen.streams.remove(index);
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
    let who = Who::of(&request, address.1.map(|peer| peer.ip()));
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
    if seen.known.len() < KNOWN {
        seen.known.insert(who);
    }
    if !streams {
        return response;
    }
    seen.streams.push((id, called, who));
    drop(seen);
    let reading = Reading(phones, id);
    response.map(|body| {
        Body::from_stream(body.into_data_stream().map(move |part| {
            let _ = &reading;
            part
        }))
    })
}
