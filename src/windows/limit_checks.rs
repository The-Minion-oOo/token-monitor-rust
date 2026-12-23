//! Checks the enabled limits that need no pasted credential, away from the UI thread.

use super::limit_readings::{Provider, Quota, State, Status};
use super::limit_settings::Saved;
use burn_rate::BurnRate;
use chrono::{TimeDelta, Utc};
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub(super) mod burn_rate;

/// Two here and the separate Codex check make the desktop app's three at once.
const AT_ONCE: usize = 2;
const RETRY: Duration = Duration::from_secs(5);
const RETRY_LIMIT: Duration = Duration::from_secs(5 * 60);
/// A provider can take a moment to start its next window.
const AFTER_RESET: Duration = Duration::from_secs(30);
const MIN_AGE: Duration = Duration::from_secs(10 * 60);

/// How long a reading counts as current: two intervals, and at least ten minutes.
pub(super) fn max_age(settings: Saved) -> TimeDelta {
    TimeDelta::from_std((2 * settings.interval()).max(MIN_AGE)).expect("a short interval")
}

#[derive(Default)]
enum Next {
    /// Never checked, or asked to check again.
    #[default]
    Now,
    Interval {
        started: Instant,
        reset: Option<Instant>,
    },
    Retry {
        at: Instant,
        limited: bool,
    },
    /// Signed out. Only a refresh checks again.
    Stopped,
}

/// Decides when one provider is checked again.
#[derive(Default)]
pub(super) struct Timing {
    next: Next,
    failures: u32,
    burn: BurnRate,
}

impl Timing {
    pub(super) fn started(&mut self, now: Instant) {
        self.next = Next::Interval {
            started: now,
            reset: None,
        };
    }

    /// `random` is between 0 and 1.
    pub(super) fn finished(
        &mut self,
        result: Result<&Quota, Status>,
        started: Instant,
        now: Instant,
        random: f64,
    ) {
        let interval = |reset| Next::Interval { started, reset };
        self.next = match result {
            Ok(quota) => {
                self.failures = 0;
                self.burn.record(quota.checked, &quota.windows);
                let resets = quota.windows.iter().filter_map(|window| window.reset);
                let waits = resets.filter_map(|reset| (reset - Utc::now()).to_std().ok());
                interval(waits.min().map(|wait| now + wait + AFTER_RESET))
            }
            Err(Status::SignedOut) => Next::Stopped,
            Err(status @ (Status::RateLimited | Status::Unavailable)) => {
                let cap = RETRY * 2u32.pow(self.failures.min(6));
                self.failures += 1;
                Next::Retry {
                    at: now + cap.min(RETRY_LIMIT).mul_f64(0.5 + random / 2.0),
                    limited: status == Status::RateLimited,
                }
            }
            Err(_) => {
                self.failures = 0;
                interval(None)
            }
        };
    }

    /// Checks right away, unless the provider asked for fewer requests.
    pub(super) fn refresh(&mut self) {
        if !matches!(self.next, Next::Retry { limited: true, .. }) {
            self.next = Next::Now;
        }
    }

    /// When the next check is due. `None` waits for a refresh.
    pub(super) fn due(&self, settings: Saved, now: Instant) -> Option<Instant> {
        match self.next {
            Next::Now => Some(now),
            Next::Interval { started, reset } => {
                let timed = started + self.interval(settings);
                Some(reset.map_or(timed, |reset| timed.min(reset)))
            }
            Next::Retry { at, .. } => Some(at),
            Next::Stopped => None,
        }
    }

    pub(super) fn interval(&self, settings: Saved) -> Duration {
        if settings.adaptive {
            self.burn.interval()
        } else {
            settings.interval()
        }
    }
}

/// Between 0 and 1, so several copies of the app don't retry together.
pub(super) fn random() -> f64 {
    RandomState::new().hash_one(0) as f64 / u64::MAX as f64
}

struct Running {
    started: Instant,
    cancelled: Arc<AtomicBool>,
}

struct Lane {
    id: &'static str,
    check: &'static str,
    wanted: bool,
    timing: Timing,
    status: Status,
    /// The last good reading. It stays through a failure that can pass.
    quota: Option<Quota>,
    running: Option<Running>,
}

struct Job {
    id: &'static str,
    check: &'static str,
    max_age: TimeDelta,
    cancelled: Arc<AtomicBool>,
}

/// The queue without its threads or clock.
#[derive(Default)]
struct Lanes {
    lanes: Vec<Lane>,
    settings: Saved,
}

impl Lanes {
    fn configure(&mut self, wanted: &[(&'static str, &'static str)], settings: Saved) {
        self.settings = settings;
        for lane in &mut self.lanes {
            let keep = wanted.iter().any(|(id, _)| *id == lane.id);
            if lane.wanted && !keep {
                lane.wanted = false;
                if let Some(running) = &lane.running {
                    running.cancelled.store(true, Ordering::Relaxed);
                }
            }
            if keep && !lane.wanted {
                *lane = Lane {
                    running: lane.running.take(),
                    ..Lane::new(lane.id, lane.check)
                };
            }
        }
        // A cancelled check still has to end before the same tool starts another.
        self.lanes
            .retain(|lane| lane.wanted || lane.running.is_some());
        for &(id, check) in wanted {
            if self.lanes.iter().all(|lane| lane.id != id) {
                self.lanes.push(Lane::new(id, check));
            }
        }
    }

    fn refresh(&mut self) {
        for lane in self.lanes.iter_mut().filter(|lane| lane.running.is_none()) {
            lane.timing.refresh();
        }
    }

    fn start(&mut self, now: Instant) -> Vec<Job> {
        let settings = self.settings;
        let busy = self.lanes.iter().filter(|lane| lane.running.is_some());
        let free = AT_ONCE.saturating_sub(busy.count());
        let mut due: Vec<_> = self
            .lanes
            .iter_mut()
            .filter(|lane| lane.wanted && lane.running.is_none())
            .filter_map(|lane| Some((lane.timing.due(settings, now)?, lane)))
            .filter(|(due, _)| *due <= now)
            .collect();
        due.sort_by_key(|(due, _)| *due);
        due.into_iter()
            .take(free)
            .map(|(_, lane)| {
                let cancelled = Arc::new(AtomicBool::new(false));
                lane.timing.started(now);
                lane.running = Some(Running {
                    started: now,
                    cancelled: Arc::clone(&cancelled),
                });
                Job {
                    id: lane.id,
                    check: lane.check,
                    max_age: max_age(settings),
                    cancelled,
                }
            })
            .collect()
    }

    fn finish(&mut self, id: &str, result: Result<Quota, Status>, now: Instant, random: f64) {
        let Some(lane) = self.lanes.iter_mut().find(|lane| lane.id == id) else {
            return;
        };
        let Some(running) = lane.running.take() else {
            return;
        };
        if running.cancelled.load(Ordering::Relaxed) {
            self.lanes.retain(|lane| lane.wanted);
            return;
        }
        let outcome = result.as_ref().map_err(|status| *status);
        lane.timing.finished(outcome, running.started, now, random);
        match result {
            Ok(quota) => {
                lane.status = Status::Ready;
                lane.quota = Some(quota);
            }
            Err(status) => {
                lane.status = status;
                if !status.passes() {
                    lane.quota = None;
                }
            }
        }
    }

    /// When to look again. A finished check looks by itself, so a full queue waits for one.
    fn wake(&self, now: Instant) -> Option<Instant> {
        let busy = self.lanes.iter().filter(|lane| lane.running.is_some());
        if busy.count() >= AT_ONCE {
            return None;
        }
        self.lanes
            .iter()
            .filter(|lane| lane.wanted && lane.running.is_none())
            .filter_map(|lane| lane.timing.due(self.settings, now))
            .min()
    }

    fn states(&self) -> Vec<State> {
        self.lanes
            .iter()
            .filter(|lane| lane.wanted)
            .filter_map(|lane| {
                Some(State {
                    provider: Provider::find(lane.check)?,
                    status: lane.status,
                    quota: lane.quota.clone(),
                })
            })
            .collect()
    }
}

impl Lane {
    fn new(id: &'static str, check: &'static str) -> Self {
        Self {
            id,
            check,
            wanted: true,
            timing: Timing::default(),
            status: Status::Pending,
            quota: None,
            running: None,
        }
    }
}

impl Drop for Lanes {
    fn drop(&mut self) {
        for running in self.lanes.iter().filter_map(|lane| lane.running.as_ref()) {
            running.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

enum Message {
    Configure(Vec<(&'static str, &'static str)>, Saved),
    Refresh,
    Done(&'static str, Result<Quota, Status>),
    Stop,
}

type Check = dyn Fn(&str, TimeDelta, &AtomicBool) -> Result<Quota, Status> + Send + Sync;
type Wake = dyn Fn() + Send + Sync;

/// Its thread starts with the first enabled tool and sleeps between checks.
pub(super) struct Checks {
    check: Arc<Check>,
    wake: Arc<Wake>,
    configured: (Vec<(&'static str, &'static str)>, Saved),
    messages: Option<Sender<Message>>,
    states: Arc<Mutex<Vec<State>>>,
}

impl Checks {
    pub(super) fn new(
        check: impl Fn(&str, TimeDelta, &AtomicBool) -> Result<Quota, Status> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            check: Arc::new(check),
            wake: Arc::new(wake),
            configured: Default::default(),
            messages: None,
            states: Arc::default(),
        }
    }

    /// `wanted` pairs each enabled tool with its check. Leaving a tool out cancels
    /// its check and drops its reading.
    pub(super) fn configure(&mut self, wanted: Vec<(&'static str, &'static str)>, settings: Saved) {
        let next = (wanted, settings);
        if self.configured == next {
            return;
        }
        self.configured = next.clone();
        if self.messages.is_none() && !next.0.is_empty() {
            self.messages = self.spawn();
        }
        self.send(Message::Configure(next.0, next.1));
    }

    pub(super) fn refresh(&self) {
        self.send(Message::Refresh);
    }

    pub(super) fn states(&self) -> Vec<State> {
        self.states.lock().expect("Limit checks").clone()
    }

    fn send(&self, message: Message) {
        if let Some(messages) = &self.messages {
            let _ = messages.send(message);
        }
    }

    fn spawn(&self) -> Option<Sender<Message>> {
        let (sender, messages) = mpsc::channel();
        let done = sender.clone();
        let (check, wake) = (Arc::clone(&self.check), Arc::clone(&self.wake));
        let states = Arc::clone(&self.states);
        thread::Builder::new()
            .name("limit-checks".into())
            .spawn(move || {
                let mut lanes = Lanes::default();
                loop {
                    for job in lanes.start(Instant::now()) {
                        let (check, done) = (Arc::clone(&check), done.clone());
                        thread::spawn(move || {
                            let result = check(job.check, job.max_age, &job.cancelled);
                            let _ = done.send(Message::Done(job.id, result));
                        });
                    }
                    let current = lanes.states();
                    let mut shown = states.lock().expect("Limit checks");
                    if *shown != current {
                        *shown = current;
                        drop(shown);
                        wake();
                    } else {
                        drop(shown);
                    }
                    let now = Instant::now();
                    let message = match lanes.wake(now) {
                        Some(at) => messages.recv_timeout(at.saturating_duration_since(now)),
                        None => messages.recv().map_err(RecvTimeoutError::from),
                    };
                    match message {
                        Ok(Message::Configure(wanted, settings)) => {
                            lanes.configure(&wanted, settings);
                        }
                        Ok(Message::Refresh) => lanes.refresh(),
                        Ok(Message::Done(id, result)) => {
                            lanes.finish(id, result, Instant::now(), random());
                        }
                        Err(RecvTimeoutError::Timeout) => (),
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .ok()?;
        Some(sender)
    }
}

impl Drop for Checks {
    fn drop(&mut self) {
        self.send(Message::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::limit_readings::{Window, tests::quota};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;

    const MUSE: (&str, &str) = ("muse", "muse");
    const AGY: (&str, &str) = ("antigravity", "antigravity");
    const ARK: (&str, &str) = ("volcengine", "volcengine");

    fn settings(text: &str) -> Saved {
        serde_json::from_str(text).unwrap()
    }

    fn seconds(count: u64) -> Duration {
        Duration::from_secs(count)
    }

    fn reading(used: f64) -> Quota {
        let provider = Provider::find("muse").unwrap();
        quota(provider, vec![Window::timed(300, used, None)])
    }

    fn ids(jobs: &[Job]) -> Vec<&str> {
        jobs.iter().map(|job| job.id).collect()
    }

    #[test]
    fn a_reading_waits_for_the_interval_or_the_next_reset() {
        let now = Instant::now();
        let mut timing = Timing::default();
        let fixed = settings(r#"{"refresh_minutes":15}"#);
        assert_eq!(timing.due(fixed, now), Some(now));
        timing.started(now);
        timing.finished(Ok(&reading(10.0)), now, now + seconds(3), 0.5);
        assert_eq!(timing.due(fixed, now), Some(now + seconds(900)));
        // A new interval counts from the same check.
        assert_eq!(timing.due(settings("{}"), now), Some(now + seconds(300)));
        let adaptive = settings(r#"{"adaptive":true,"refresh_minutes":30}"#);
        assert_eq!(timing.due(adaptive, now), Some(now + seconds(300)));

        let at = |offset| Some(Utc::now() + TimeDelta::seconds(offset));
        let mut soon = reading(10.0);
        soon.windows[0].reset = at(60);
        timing.finished(Ok(&soon), now, now, 0.5);
        let due = timing.due(fixed, now).unwrap() - now;
        assert!(due > seconds(85) && due <= seconds(90), "{due:?}");
        // A provider that still reports the old reset is not asked again early.
        soon.windows[0].reset = at(-5);
        timing.finished(Ok(&soon), now, now, 0.5);
        assert_eq!(timing.due(fixed, now), Some(now + seconds(900)));
    }

    #[test]
    fn failures_back_off_and_only_a_rate_limit_outlasts_a_refresh() {
        let now = Instant::now();
        let saved = Saved::default();
        let mut timing = Timing::default();
        let wait = |timing: &mut Timing, status, random| {
            timing.finished(Err(status), now, now, random);
            timing.due(saved, now).map(|due| (due - now).as_secs_f64())
        };
        for expected in [5.0, 10.0, 20.0, 40.0, 80.0, 160.0, 300.0, 300.0] {
            assert_eq!(wait(&mut timing, Status::Unavailable, 1.0), Some(expected));
        }
        assert_eq!(wait(&mut timing, Status::Unavailable, 0.0), Some(150.0));
        timing.refresh();
        assert_eq!(timing.due(saved, now), Some(now));

        assert_eq!(wait(&mut timing, Status::RateLimited, 1.0), Some(300.0));
        timing.refresh();
        assert_eq!(timing.due(saved, now), Some(now + seconds(300)));
        // One good reading starts the back-off over.
        timing.finished(Ok(&reading(1.0)), now, now, 0.0);
        assert_eq!(wait(&mut timing, Status::Unavailable, 1.0), Some(5.0));

        assert_eq!(wait(&mut timing, Status::NotSetUp, 1.0), Some(300.0));
        assert_eq!(wait(&mut timing, Status::SignedOut, 1.0), None);
        timing.refresh();
        assert_eq!(timing.due(saved, now), Some(now));
        assert!((0.0..=1.0).contains(&random()));
    }

    #[test]
    fn two_run_at_once_and_a_tool_never_overlaps_itself() {
        let now = Instant::now();
        let mut lanes = Lanes::default();
        lanes.configure(&[AGY, MUSE, ARK], Saved::default());
        let first = lanes.start(now);
        assert_eq!(ids(&first), ["antigravity", "muse"]);
        // The third waits for a free place, not for a time.
        assert!(lanes.start(now + seconds(600)).is_empty());
        assert_eq!(lanes.wake(now), None);
        lanes.refresh();
        lanes.finish("muse", Ok(reading(20.0)), now, 0.5);
        assert_eq!(ids(&lanes.start(now)), ["volcengine"]);
        assert!(lanes.start(now).is_empty());

        // Turned off and on again while its check is still ending.
        lanes.finish("volcengine", Ok(reading(20.0)), now, 0.5);
        lanes.configure(&[MUSE], Saved::default());
        assert!(first[0].cancelled.load(Ordering::Relaxed));
        lanes.configure(&[AGY, MUSE], Saved::default());
        assert!(lanes.start(now).is_empty());
        lanes.finish("antigravity", Ok(reading(99.0)), now, 0.5);
        assert_eq!(lanes.states()[0].status, Status::Pending);
        assert!(lanes.states().iter().all(|state| {
            let used = state.quota.as_ref().map(|quota| quota.windows[0].used);
            used != Some(Some(99.0))
        }));
        let again = lanes.start(now);
        assert_eq!(ids(&again), ["antigravity"]);
        // Nothing is left to run or wait for once every tool is off.
        lanes.configure(&[], Saved::default());
        lanes.finish("antigravity", Ok(reading(1.0)), now, 0.5);
        assert!(lanes.lanes.is_empty() && lanes.wake(now).is_none());
        drop(lanes);
        assert!(again[0].cancelled.load(Ordering::Relaxed));
    }

    #[test]
    fn a_passing_failure_keeps_the_last_reading_and_a_sign_out_drops_it() {
        let now = Instant::now();
        let mut lanes = Lanes::default();
        lanes.configure(&[MUSE], Saved::default());
        let check = |lanes: &mut Lanes, result| {
            lanes.refresh();
            assert_eq!(lanes.start(now).len(), 1);
            lanes.finish("muse", result, now, 0.5);
            let state = lanes.states().remove(0);
            (state.status, state.quota.is_some())
        };
        assert_eq!(check(&mut lanes, Ok(reading(40.0))), (Status::Ready, true));
        assert_eq!(
            check(&mut lanes, Err(Status::Unavailable)),
            (Status::Unavailable, true)
        );
        assert_eq!(
            check(&mut lanes, Err(Status::SignedOut)),
            (Status::SignedOut, false)
        );
        // Signed out, it waits for a refresh however long that takes.
        assert!(lanes.start(now + seconds(86_400)).is_empty());
        assert_eq!(lanes.wake(now), None);
        check(&mut lanes, Ok(reading(40.0)));
        assert_eq!(
            check(&mut lanes, Err(Status::NotSetUp)),
            (Status::NotSetUp, false)
        );
    }

    #[test]
    fn readings_age_after_two_intervals_and_at_least_ten_minutes() {
        for (minutes, age) in [(1, 10), (5, 10), (15, 30), (30, 60)] {
            let saved = settings(&format!(r#"{{"refresh_minutes":{minutes}}}"#));
            assert_eq!(max_age(saved), TimeDelta::minutes(age));
        }
    }

    /// Asks a server on this computer and reads the percentage it returns.
    fn ask(port: u16) -> Result<Quota, Status> {
        let mut answer = String::new();
        TcpStream::connect(("127.0.0.1", port))
            .and_then(|mut server| server.read_to_string(&mut answer))
            .map_err(|_| Status::Unavailable)?;
        answer.parse().map(reading).map_err(|_| Status::RateLimited)
    }

    #[test]
    fn nothing_is_asked_while_off_and_a_change_wakes_the_app_once() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let mut checks = Checks::new(
            move |_, _, _| ask(port),
            move || {
                counted.fetch_add(1, Ordering::Relaxed);
            },
        );
        let answer = |text: &str| {
            let start = Instant::now();
            loop {
                assert!(start.elapsed() < seconds(10));
                if let Ok((mut client, _)) = server.accept() {
                    client.write_all(text.as_bytes()).unwrap();
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
        };
        let settle = |checks: &Checks, status| {
            let start = Instant::now();
            while checks.states().first().map(|state| state.status) != Some(status) {
                assert!(start.elapsed() < seconds(10));
                thread::sleep(Duration::from_millis(5));
            }
        };
        let quiet = || {
            thread::sleep(Duration::from_millis(100));
            server.accept().is_err()
        };
        checks.configure(Vec::new(), Saved::default());
        checks.refresh();
        assert!(checks.messages.is_none() && quiet());

        checks.configure(vec![MUSE], Saved::default());
        answer("35");
        settle(&checks, Status::Ready);
        // One for the waiting row and one for the reading. Then it sleeps.
        assert!(quiet());
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        checks.configure(vec![MUSE], Saved::default());
        assert!(quiet());

        checks.refresh();
        answer("slow down");
        settle(&checks, Status::RateLimited);
        assert!(checks.states()[0].quota.is_some());
        checks.refresh();
        assert!(quiet());

        checks.configure(Vec::new(), Saved::default());
        checks.refresh();
        assert!(quiet() && checks.states().is_empty());
    }

    #[test]
    fn closing_cancels_a_running_check() {
        let (started, running) = mpsc::channel();
        let (ended, stopped) = mpsc::channel();
        let mut checks = Checks::new(
            move |_, _, cancelled| {
                started.send(()).unwrap();
                while !cancelled.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
                ended.send(()).unwrap();
                Err(Status::Unavailable)
            },
            || (),
        );
        checks.configure(vec![AGY], Saved::default());
        running.recv_timeout(seconds(10)).unwrap();
        drop(checks);
        stopped.recv_timeout(seconds(10)).unwrap();
    }
}
