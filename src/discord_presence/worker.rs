use super::Activity;
use super::ipc::{Endpoint, Rpc};
use chrono::{DateTime, Local, NaiveDate, Utc};
use eframe::egui::Context;
use std::io;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until, timeout};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(1);
const UPDATE_INTERVAL: Duration = Duration::from_secs(15);
const RECONNECT_INTERVAL: Duration = Duration::from_secs(30);
const CLOCK_CHECK: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Request {
    pub(super) activation: u64,
    pub(super) application: u64,
    pub(super) day: NaiveDate,
    pub(super) expires: Option<DateTime<Utc>>,
    pub(super) activity: Activity,
}

impl Request {
    fn fresh(&self) -> bool {
        self.day == Local::now().date_naive() && self.expires.is_none_or(|end| Utc::now() < end)
    }

    fn same_session(&self, previous: &Self) -> bool {
        self.activation == previous.activation
            && self.application == previous.application
            && self.day == previous.day
    }

    fn clock_check_at(&self, now: Instant) -> Instant {
        let left = self.expires.map_or(CLOCK_CHECK, |end| {
            (end - Utc::now())
                .to_std()
                .unwrap_or_default()
                .min(CLOCK_CHECK)
        });
        now + left
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum State {
    Idle,
    Connecting,
    Sharing,
    Waiting,
}

pub(super) struct Worker {
    desired: Option<watch::Sender<Option<Request>>>,
    updates: Receiver<State>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start(ctx: Context, endpoint: Endpoint) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (desired, changes) = watch::channel(None);
        let (sender, updates) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("discord-presence".into())
            .spawn(move || {
                let mut previous = State::Idle;
                runtime.block_on(run(endpoint, changes, move |state| {
                    if state != previous {
                        previous = state;
                        if sender.send(state).is_ok() {
                            ctx.request_repaint();
                        }
                    }
                }));
            })?;
        Ok(Self {
            desired: Some(desired),
            updates,
            thread: Some(thread),
        })
    }

    pub(super) fn change(&self, request: Option<Request>) {
        if let Some(desired) = &self.desired {
            desired.send_replace(request);
        }
    }

    pub(super) fn status(&self) -> Option<State> {
        self.updates.try_iter().last()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.change(None);
        self.desired.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

async fn run(
    endpoint: Endpoint,
    mut changes: watch::Receiver<Option<Request>>,
    mut state: impl FnMut(State),
) {
    loop {
        let wanted = changes.borrow_and_update().clone().filter(Request::fresh);
        let Some(wanted) = wanted else {
            state(State::Idle);
            if changes.changed().await.is_err() {
                break;
            }
            continue;
        };
        state(State::Connecting);
        let connection = timeout(CONNECT_TIMEOUT, async {
            let mut rpc = endpoint.connect().await?;
            rpc.handshake(wanted.application).await?;
            Ok::<_, io::Error>(rpc)
        })
        .await;
        if let Ok(Ok(rpc)) = connection {
            let ended = session(rpc, &wanted, &mut changes, &mut state).await;
            if ended.is_ok() {
                continue;
            }
        }
        if !changes
            .borrow()
            .as_ref()
            .is_some_and(|next| next.same_session(&wanted) && next.fresh())
        {
            continue;
        }
        state(State::Waiting);
        tokio::select! {
            _ = sleep(RECONNECT_INTERVAL) => (),
            outcome = changes.wait_for(|next| {
                next.as_ref().is_none_or(|next| !next.same_session(&wanted) || !next.fresh())
            }) => {
                if outcome.is_err() {
                    break;
                }
            }
        }
    }
}

async fn session<T: AsyncRead + AsyncWrite + Unpin>(
    mut rpc: Rpc<T>,
    initial: &Request,
    changes: &mut watch::Receiver<Option<Request>>,
    state: &mut impl FnMut(State),
) -> io::Result<()> {
    let mut last_sent: Option<(Instant, Activity)> = None;
    loop {
        let wanted = changes
            .borrow_and_update()
            .clone()
            .filter(|next| next.same_session(initial) && next.fresh());
        let Some(wanted) = wanted else {
            break;
        };
        let now = Instant::now();
        let due = match &last_sent {
            Some((_, activity)) if activity == &wanted.activity => None,
            Some((sent, _)) => Some(*sent + UPDATE_INTERVAL),
            None => Some(now),
        };
        if due.is_some_and(|deadline| deadline <= now) {
            timeout(MESSAGE_TIMEOUT, rpc.activity(Some(&wanted.activity))).await??;
            last_sent = Some((Instant::now(), wanted.activity));
            state(State::Sharing);
            continue;
        }
        let clock_check = wanted.clock_check_at(now);
        let deadline = due.map_or(clock_check, |due| due.min(clock_check));
        tokio::select! {
            biased;
            next = changes.changed() => {
                if next.is_err() {
                    break;
                }
            }
            frame = rpc.read() => {
                timeout(MESSAGE_TIMEOUT, rpc.handle(frame?)).await??;
            }
            _ = sleep_until(deadline) => ()
        }
    }
    if last_sent.is_some() {
        // The client also discards the activity when its IPC connection closes.
        let _ = timeout(MESSAGE_TIMEOUT, rpc.activity(None)).await;
    }
    Ok(())
}
