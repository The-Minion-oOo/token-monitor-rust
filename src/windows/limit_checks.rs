//! Checks the enabled limits away from the UI thread: signed-in CLIs, saved credentials and
//! sign-ins that are already on this computer.

use super::agy_accounts::Profile;
use super::codex_limits::accounts::Beside;
use super::limit_credentials::{Record, vault};
use super::limit_readings::{Provider, Quota, State, Status};
use super::limit_settings::Saved;
use super::tool_limits::OPENCODE_LOCAL;
use burn_rate::BurnRate;
use chrono::{TimeDelta, Utc};
use std::hash::{BuildHasher, RandomState};
use std::panic::{AssertUnwindSafe, catch_unwind};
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
/// A reset can bring a check forward, but no closer than this to the last one.
const APART: Duration = Duration::from_secs(60);
const MIN_AGE: Duration = Duration::from_secs(10 * 60);
/// After this many failures in a row a check waits for the chosen interval too.
const QUICK_RETRIES: u32 = 6;
/// How often the file of a refused sign-in is checked for changes during backoff.
pub(super) const LOOK: Duration = Duration::from_secs(60);
/// The wait doubles at most five times after repeated refusals.
const REFUSAL_DOUBLINGS: u32 = 5;
/// The most that is added to a wait the provider asked for.
const JITTER: Duration = Duration::from_secs(5);

/// Where a check gets what it signs in with.
#[derive(Clone, PartialEq)]
pub(super) enum Origin {
    Cli,
    /// Another app's file or an environment variable.
    SignIn,
    Saved(Record),
    /// A Codex profile beside the active one.
    Codex(Beside),
    /// One of several accounts of the Antigravity CLI.
    Agy(Profile),
}

/// One background check of an enabled tool. A replaced credential makes it another check.
#[derive(Clone, PartialEq)]
pub(super) struct Wanted {
    pub(super) tool: &'static str,
    pub(super) check: &'static str,
    pub(super) origin: Origin,
}

impl Wanted {
    /// The saved account it reads.
    fn slot(&self) -> Option<u64> {
        match &self.origin {
            Origin::Saved(record) => Some(record.id),
            Origin::Codex(profile) => Some(profile.slot()),
            Origin::Agy(profile) => profile.slot,
            Origin::Cli | Origin::SignIn => None,
        }
    }

    fn agy(&self) -> Option<&Profile> {
        match &self.origin {
            Origin::Agy(profile) => Some(profile),
            _ => None,
        }
    }
}

/// Why a check has no reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Failure {
    pub(super) status: Status,
    /// How long the provider asked to be left alone.
    pub(super) wait: Option<Duration>,
    /// A hash of the sign-in on this computer that the provider refused.
    pub(super) refused: Option<[u8; 32]>,
    /// The provider knows the account and says that it has no such plan.
    pub(super) no_plan: bool,
}

impl From<Status> for Failure {
    fn from(status: Status) -> Self {
        Self {
            status,
            wait: None,
            refused: None,
            no_plan: false,
        }
    }
}

impl Failure {
    pub(super) fn refused(sign_in: [u8; 32]) -> Self {
        Self {
            refused: Some(sign_in),
            ..Status::SignedOut.into()
        }
    }
}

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
        started: Instant,
        at: Instant,
        limited: bool,
    },
}

/// Decides when one provider is checked again.
#[derive(Default)]
pub(super) struct Timing {
    next: Next,
    failures: u32,
    refusals: u32,
    burn: BurnRate,
    /// A provider can ask for more time between checks than the settings do.
    least: Duration,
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
        result: Result<&Quota, Failure>,
        started: Instant,
        now: Instant,
        random: f64,
    ) {
        let interval = |reset| Next::Interval { started, reset };
        self.next = match result {
            Ok(quota) => {
                (self.failures, self.refusals) = (0, 0);
                self.burn.record(quota.checked, &quota.windows);
                let resets = quota.windows.iter().filter_map(|window| window.reset);
                let waits = resets.filter_map(|reset| (reset - Utc::now()).to_std().ok());
                let reset = waits.min().map(|wait| now + wait + AFTER_RESET);
                interval(reset.map(|reset| reset.max(started + APART)))
            }
            Err(failure) => match failure.status {
                Status::Rejected => {
                    self.failures = 0;
                    self.refusals = self.refusals.saturating_add(1);
                    interval(None)
                }
                status @ (Status::RateLimited | Status::Unavailable) => {
                    let cap = RETRY * 2u32.pow(self.failures.min(QUICK_RETRIES));
                    self.failures += 1;
                    let wait = match failure.wait {
                        Some(wait) => wait + JITTER.min(wait / 10).mul_f64(random),
                        None => cap.min(RETRY_LIMIT).mul_f64(0.5 + random / 2.0),
                    };
                    Next::Retry {
                        started,
                        at: now + wait,
                        limited: status == Status::RateLimited,
                    }
                }
                _ => {
                    (self.failures, self.refusals) = (0, 0);
                    interval(None)
                }
            },
        };
    }

    /// Whether the provider asked for fewer requests.
    fn limited(&self) -> bool {
        matches!(self.next, Next::Retry { limited: true, .. })
    }

    /// Checks right away, unless the provider asked for fewer requests.
    pub(super) fn refresh(&mut self) {
        if !self.limited() {
            self.next = Next::Now;
        }
    }

    /// When the next check is due.
    pub(super) fn due(&self, settings: Saved, now: Instant) -> Instant {
        match self.next {
            Next::Now => now,
            Next::Interval { started, reset } => {
                let timed = started + self.interval(settings) * refusal_intervals(self.refusals);
                reset.map_or(timed, |reset| timed.min(reset))
            }
            Next::Retry { started, at, .. } if self.failures > QUICK_RETRIES => {
                at.max(started + self.interval(settings))
            }
            Next::Retry { at, .. } => at,
        }
    }

    pub(super) fn interval(&self, settings: Saved) -> Duration {
        let chosen = if settings.adaptive {
            self.burn.interval()
        } else {
            settings.interval()
        };
        chosen.max(self.least)
    }
}

fn refusal_intervals(refusals: u32) -> u32 {
    1 << refusals.saturating_sub(1).min(REFUSAL_DOUBLINGS)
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
    check: Wanted,
    wanted: bool,
    timing: Timing,
    status: Status,
    /// The last good reading. It stays through a failure that can pass.
    quota: Option<Quota>,
    refused: Option<Refused>,
    no_plan: bool,
    /// Someone asked for it, and that check hasn't ended yet.
    asked: bool,
    running: Option<Running>,
}

struct Refused {
    sign_in: [u8; 32],
    times: u32,
    at: Instant,
}

#[derive(Clone)]
pub(super) struct Job {
    pub(super) wanted: Wanted,
    pub(super) max_age: TimeDelta,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) refused: Option<[u8; 32]>,
}

/// The queue without its threads or clock.
#[derive(Default)]
struct Lanes {
    lanes: Vec<Lane>,
    settings: Saved,
    /// The waits of rate-limited checks that were turned off or got another credential.
    held: Vec<(&'static str, Timing)>,
}

impl Lanes {
    fn configure(&mut self, wanted: &[Wanted], settings: Saved) {
        self.settings = settings;
        for lane in &mut self.lanes {
            let age = lane.max_age(settings);
            if let Some(quota) = &mut lane.quota {
                quota.keep_for(age);
            }
        }
        // A switch only changes where the login of an account is, so its reading stays.
        let moved: Vec<_> = self
            .lanes
            .iter()
            .filter(|lane| lane.wanted && !wanted.contains(&lane.check))
            .filter_map(|lane| Some((lane.check.agy()?.email.clone(), lane.quota.clone()?)))
            .collect();
        for lane in &mut self.lanes {
            let keep = wanted.contains(&lane.check);
            if lane.wanted && !keep {
                lane.wanted = false;
                if let Some(running) = &lane.running {
                    running.cancelled.store(true, Ordering::Relaxed);
                }
            }
            if keep && !lane.wanted {
                *lane = Lane {
                    running: lane.running.take(),
                    ..Lane::new(lane.check.clone())
                };
            }
        }
        // A cancelled check still has to end before the same one starts again.
        self.drop_unwanted();
        for check in wanted {
            if self.lanes.iter().all(|lane| lane.check != *check) {
                let mut lane = Lane::new(check.clone());
                let before = check.agy().and_then(|own| {
                    let mut moved = moved.iter();
                    moved.find(|(email, _)| *email == own.email)
                });
                if let Some((_, quota)) = before {
                    lane.quota = Some(quota.clone());
                    lane.status = Status::Ready;
                }
                let held = self.held.iter().position(|(id, _)| *id == check.check);
                if let Some(held) = held {
                    lane.timing = self.held.remove(held).1;
                    lane.status = Status::RateLimited;
                }
                self.lanes.push(lane);
            }
        }
        // The accounts of a tool stay in the order they were saved.
        self.lanes
            .sort_by_key(|lane| wanted.iter().position(|check| *check == lane.check));
    }

    /// Turning a tool off or replacing its credential doesn't end a wait the provider asked
    /// for, so the next check of the same kind takes it over.
    fn drop_unwanted(&mut self) {
        let held = &mut self.held;
        self.lanes.retain_mut(|lane| {
            let keep = lane.wanted || lane.running.is_some();
            if !keep && lane.timing.limited() {
                held.retain(|(id, _)| *id != lane.check.check);
                held.push((lane.check.check, std::mem::take(&mut lane.timing)));
            }
            keep
        });
    }

    fn refresh(&mut self, tool: Option<&str>) {
        self.refresh_any(|check| tool.is_none_or(|tool| check.tool == tool));
    }

    fn refresh_any(&mut self, wanted: impl Fn(&Wanted) -> bool) {
        for lane in self.lanes.iter_mut().filter(|lane| wanted(&lane.check)) {
            lane.asked = lane.running.is_some() || !lane.timing.limited();
            if lane.running.is_none() {
                lane.timing.refresh();
                lane.refused = None;
            }
        }
    }

    /// The checks someone waits for.
    fn asked(&self) -> Vec<(Provider, Option<u64>)> {
        let estimates = self.estimates();
        let asked = self.lanes.iter().filter(|lane| lane.wanted && lane.asked);
        let asked = asked.filter(|lane| estimates || !lane.local());
        asked
            .filter_map(|lane| Some((Provider::find(lane.check.check)?, lane.check.slot())))
            .collect()
    }

    /// Whether the messages on this computer stand in for OpenCode: while nothing else has a
    /// current reading, and never after an answer that there is no plan.
    fn estimates(&self) -> bool {
        let now = Utc::now();
        let others = |lane: &&Lane| lane.wanted && lane.check.tool == "opencode" && !lane.local();
        self.lanes.iter().filter(others).all(|lane| {
            let current = lane
                .quota
                .as_ref()
                .is_some_and(|quota| now < quota.expires());
            !current && !lane.no_plan && lane.status != Status::Pending
        })
    }

    fn start(&mut self, now: Instant) -> Vec<Job> {
        let settings = self.settings;
        let estimates = self.estimates();
        let busy = self.lanes.iter().filter(|lane| lane.running.is_some());
        let free = AT_ONCE.saturating_sub(busy.count());
        let mut due: Vec<_> = self
            .lanes
            .iter_mut()
            .filter(|lane| lane.wanted && lane.running.is_none())
            .filter(|lane| estimates || !lane.local())
            .map(|lane| (lane.timing.due(settings, now), lane))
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
                    wanted: lane.check.clone(),
                    max_age: lane.max_age(settings),
                    cancelled,
                    refused: lane.resting(settings, now),
                }
            })
            .collect()
    }

    fn finish(
        &mut self,
        check: &Wanted,
        result: Result<Quota, Failure>,
        now: Instant,
        random: f64,
    ) {
        let Some(lane) = self.lanes.iter_mut().find(|lane| lane.check == *check) else {
            return;
        };
        let Some(running) = lane.running.take() else {
            return;
        };
        lane.asked = false;
        if running.cancelled.load(Ordering::Relaxed) {
            if let Err(failure) = result
                && failure.status == Status::RateLimited
            {
                lane.timing
                    .finished(Err(failure), running.started, now, random);
                lane.status = failure.status;
            }
            self.drop_unwanted();
            return;
        }
        let outcome = result.as_ref().map_err(|failure| *failure);
        lane.timing.finished(outcome, running.started, now, random);
        match result {
            Ok(mut quota) => {
                // The interval can have changed since the check began.
                quota.keep_for(lane.max_age(self.settings));
                if let Some(last) = &lane.quota {
                    quota.keep_chart(last, Utc::now());
                }
                lane.status = Status::Ready;
                lane.quota = Some(quota);
                lane.refused = None;
                lane.no_plan = false;
            }
            Err(failure) => {
                lane.status = failure.status;
                if let Some(sign_in) = failure.refused {
                    lane.refuse(sign_in, self.settings, running.started);
                }
                lane.no_plan = failure.no_plan;
                if !failure.status.passes() {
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
        let estimates = self.estimates();
        self.lanes
            .iter()
            .filter(|lane| lane.wanted && lane.running.is_none())
            .filter(|lane| estimates || !lane.local())
            .map(|lane| lane.timing.due(self.settings, now))
            .min()
    }

    fn states(&self) -> Vec<State> {
        let local = |lane: &Lane| lane.wanted && lane.local() && lane.quota.is_some();
        let estimated = self.lanes.iter().any(local) && self.estimates();
        self.lanes
            .iter()
            .filter(|lane| lane.wanted)
            // The estimate takes the place of the check without a reading.
            .filter(|lane| lane.check.tool != "opencode" || lane.local() == estimated)
            .filter_map(|lane| {
                let default = match &lane.check.origin {
                    Origin::Codex(profile) => profile.is_current(),
                    Origin::Agy(profile) => profile.home.is_none(),
                    _ => false,
                };
                Some(State {
                    provider: Provider::find(lane.check.check)?,
                    status: lane.status,
                    quota: lane.quota.clone(),
                    account: lane.check.slot(),
                    signed_in: default && lane.status == Status::Ready,
                })
            })
            .collect()
    }
}

impl Lane {
    fn resting(&self, settings: Saved, now: Instant) -> Option<[u8; 32]> {
        let refused = self.refused.as_ref()?;
        let again = refused.at + self.timing.interval(settings) * refusal_intervals(refused.times);
        (now < again).then_some(refused.sign_in)
    }

    fn refuse(&mut self, sign_in: [u8; 32], settings: Saved, started: Instant) {
        if self.resting(settings, started) != Some(sign_in) {
            let times = self
                .refused
                .as_ref()
                .filter(|before| before.sign_in == sign_in)
                .map_or(1, |before| before.times.saturating_add(1));
            self.refused = Some(Refused {
                sign_in,
                times,
                at: started,
            });
        }
        self.timing.next = Next::Interval {
            started,
            reset: Some(started + LOOK.min(self.timing.interval(settings))),
        };
    }

    fn local(&self) -> bool {
        self.check.check == OPENCODE_LOCAL
    }

    fn new(check: Wanted) -> Self {
        let timing = Timing {
            least: least(check.check),
            ..Timing::default()
        };
        Self {
            check,
            wanted: true,
            timing,
            status: Status::Pending,
            quota: None,
            refused: None,
            no_plan: false,
            asked: false,
            running: None,
        }
    }
}

impl Lane {
    fn max_age(&self, settings: Saved) -> TimeDelta {
        let least = TimeDelta::from_std(2 * self.timing.least).expect("a short interval");
        max_age(settings).max(least)
    }
}

/// The desktop app asks the DeepSeek platform once an hour at most.
fn least(check: &str) -> Duration {
    match check {
        "deepseek-web" => Duration::from_secs(60 * 60),
        _ => Duration::ZERO,
    }
}

impl Drop for Lanes {
    fn drop(&mut self) {
        for running in self.lanes.iter().filter_map(|lane| lane.running.as_ref()) {
            running.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

enum Again {
    /// One tool or all of them.
    Tool(Option<&'static str>),
    Account(&'static str, Option<u64>),
}

/// What the thread that asks lets the others see.
#[derive(Default, PartialEq)]
struct Shown {
    states: Vec<State>,
    /// The last refresh whose checks have all ended.
    ended: u64,
    /// The last refresh the thread has begun.
    begun: u64,
    asked: Vec<(Provider, Option<u64>)>,
}

enum Message {
    Configure(Vec<Wanted>, Saved),
    /// What to check again, and which refresh this is.
    Refresh(Again, u64),
    Done(Wanted, Box<Result<Quota, Failure>>),
    Stop,
}

type Check = dyn Fn(&Job) -> Result<Quota, Failure> + Send + Sync;
type Wake = dyn Fn() + Send + Sync;

/// Its thread starts with the first enabled tool and sleeps between checks.
pub(super) struct Checks {
    check: Arc<Check>,
    wake: Arc<Wake>,
    configured: (Vec<Wanted>, Saved),
    messages: Option<Sender<Message>>,
    /// The last refresh that was asked for.
    asked: u64,
    shown: Arc<Mutex<Shown>>,
}

impl Checks {
    pub(super) fn new(
        check: impl Fn(&Job) -> Result<Quota, Failure> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            check: Arc::new(check),
            wake: Arc::new(wake),
            configured: Default::default(),
            messages: None,
            asked: 0,
            shown: Arc::default(),
        }
    }

    /// Leaving a check out of `wanted` cancels it and drops its reading.
    pub(super) fn configure(&mut self, wanted: Vec<Wanted>, settings: Saved) {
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

    /// Checks one tool or all of them again now. Returns which refresh this is.
    pub(super) fn refresh(&mut self, tool: Option<&'static str>) -> u64 {
        self.again(Again::Tool(tool))
    }

    /// The same for one account.
    #[cfg(any(desktop, test))]
    pub(super) fn refresh_account(&mut self, check: &'static str, slot: Option<u64>) -> u64 {
        self.again(Again::Account(check, slot))
    }

    fn again(&mut self, again: Again) -> u64 {
        self.asked += 1;
        vault::ask_again();
        self.send(Message::Refresh(again, self.asked));
        self.asked
    }

    /// Whether this account has a check of its own.
    #[cfg(any(desktop, test))]
    pub(super) fn holds(&self, check: &str, slot: Option<u64>) -> bool {
        let mut wanted = self.configured.0.iter();
        wanted.any(|own| own.check == check && own.slot() == slot)
    }

    /// Whether a check of a refresh hasn't ended yet.
    #[cfg(any(desktop, test))]
    pub(super) fn waits(&self, refresh: u64, own: impl Fn(Provider, Option<u64>) -> bool) -> bool {
        let shown = self.shown.lock().expect("Limit checks");
        let begun = shown.begun >= refresh || self.messages.is_none();
        !begun
            || shown
                .asked
                .iter()
                .any(|&(provider, slot)| own(provider, slot))
    }

    pub(super) fn states(&self) -> Vec<State> {
        self.shown.lock().expect("Limit checks").states.clone()
    }

    /// Whether the thread that asks hasn't taken the first checks yet.
    pub(super) fn begins(&self) -> bool {
        !self.configured.0.is_empty() && self.states().is_empty()
    }

    /// Whether any tool could be read, once the checks of the last refresh have ended.
    pub(super) fn outcome(&self) -> Option<bool> {
        let shown = self.shown.lock().expect("Limit checks");
        let ended = shown.ended == self.asked || self.messages.is_none();
        ended.then(|| {
            shown
                .states
                .iter()
                .any(|state| state.status == Status::Ready)
        })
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
        let shown = Arc::clone(&self.shown);
        thread::Builder::new()
            .name("limit-checks".into())
            .spawn(move || {
                let mut lanes = Lanes::default();
                let mut asked = 0;
                loop {
                    for job in lanes.start(Instant::now()) {
                        let (check, done) = (Arc::clone(&check), done.clone());
                        thread::spawn(move || {
                            // A check that panics has to give its place back too.
                            let result = catch_unwind(AssertUnwindSafe(|| check(&job)))
                                .unwrap_or_else(|_| Err(Status::Unavailable.into()));
                            let _ = done.send(Message::Done(job.wanted, Box::new(result)));
                        });
                    }
                    let mut shown = shown.lock().expect("Limit checks");
                    // What is due has started, so an idle queue has answered every refresh.
                    let idle = lanes.lanes.iter().all(|lane| lane.running.is_none());
                    let current = Shown {
                        states: lanes.states(),
                        ended: if idle { asked } else { shown.ended },
                        begun: asked,
                        asked: lanes.asked(),
                    };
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
                        Ok(Message::Refresh(again, refresh)) => {
                            match again {
                                Again::Tool(tool) => lanes.refresh(tool),
                                Again::Account(check, slot) => lanes
                                    .refresh_any(|own| own.check == check && own.slot() == slot),
                            }
                            asked = refresh;
                        }
                        Ok(Message::Done(check, result)) => {
                            lanes.finish(&check, *result, Instant::now(), random());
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
pub(super) mod tests {
    use super::*;
    use crate::windows::codex_limits::history::tests::sample;
    use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
    use crate::windows::limit_credentials::Credentials;
    use crate::windows::limit_readings::{Account, Window, tests::quota};
    use crate::windows::tool_limits::Credential;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;

    const fn cli(id: &'static str) -> Wanted {
        Wanted {
            tool: id,
            check: id,
            origin: Origin::Cli,
        }
    }
    const MUSE: Wanted = cli("muse");
    const AGY: Wanted = cli("antigravity");
    const ARK: Wanted = cli("volcengine");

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
        jobs.iter().map(|job| job.wanted.check).collect()
    }

    #[test]
    fn a_reading_waits_for_the_interval_or_the_next_reset() {
        let now = Instant::now();
        let mut timing = Timing::default();
        let fixed = settings(r#"{"refresh_minutes":15}"#);
        assert_eq!(timing.due(fixed, now), now);
        timing.started(now);
        timing.finished(Ok(&reading(10.0)), now, now + seconds(3), 0.5);
        assert_eq!(timing.due(fixed, now), now + seconds(900));
        // A new interval counts from the same check.
        assert_eq!(timing.due(settings("{}"), now), now + seconds(300));
        let adaptive = settings(r#"{"adaptive":true,"refresh_minutes":30}"#);
        assert_eq!(timing.due(adaptive, now), now + seconds(300));

        let at = |offset| Some(Utc::now() + TimeDelta::seconds(offset));
        let mut soon = reading(10.0);
        soon.windows[0].reset = at(60);
        timing.finished(Ok(&soon), now, now, 0.5);
        let due = timing.due(fixed, now) - now;
        assert!(due > seconds(85) && due <= seconds(90), "{due:?}");
        soon.windows[0].reset = at(5);
        timing.finished(Ok(&soon), now, now + seconds(1), 0.5);
        assert_eq!(timing.due(fixed, now), now + seconds(60));
        // A provider that still reports the old reset is not asked again early.
        soon.windows[0].reset = at(-5);
        timing.finished(Ok(&soon), now, now, 0.5);
        assert_eq!(timing.due(fixed, now), now + seconds(900));
    }

    #[test]
    fn failures_back_off_and_only_a_rate_limit_outlasts_a_refresh() {
        let now = Instant::now();
        let saved = Saved::default();
        let mut timing = Timing::default();
        let wait = |timing: &mut Timing, status, random| {
            timing.finished(Err(Status::into(status)), now, now, random);
            (timing.due(saved, now) - now).as_secs_f64()
        };
        for expected in [5.0, 10.0, 20.0, 40.0, 80.0, 160.0, 300.0, 300.0] {
            assert_eq!(wait(&mut timing, Status::Unavailable, 1.0), expected);
        }
        // Then it is asked no more often than a provider that answers.
        assert_eq!(wait(&mut timing, Status::Unavailable, 0.0), 300.0);
        let slow = settings(r#"{"refresh_minutes":30}"#);
        assert_eq!(timing.due(slow, now), now + seconds(1800));
        timing.refresh();
        assert_eq!(timing.due(saved, now), now);

        assert_eq!(wait(&mut timing, Status::RateLimited, 1.0), 300.0);
        timing.refresh();
        assert_eq!(timing.due(saved, now), now + seconds(300));
        // One good reading starts the back-off over.
        timing.finished(Ok(&reading(1.0)), now, now, 0.0);
        assert_eq!(wait(&mut timing, Status::Unavailable, 1.0), 5.0);

        assert_eq!(wait(&mut timing, Status::NotSetUp, 1.0), 300.0);
        assert!((0.0..=1.0).contains(&random()));
    }

    #[test]
    fn deepseek_is_asked_for_the_costs_once_an_hour_or_by_a_refresh() {
        let now = Instant::now();
        let web = cli("deepseek-web");
        let mut lanes = Lanes::default();
        lanes.configure(&[web.clone(), MUSE], settings(r#"{"refresh_minutes":15}"#));
        let jobs = lanes.start(now);
        assert_eq!(jobs[0].max_age, TimeDelta::hours(2));
        assert_eq!(jobs[1].max_age, TimeDelta::minutes(30));
        for check in [&web, &MUSE] {
            lanes.finish(check, Ok(reading(10.0)), now, 0.5);
        }
        assert_eq!(ids(&lanes.start(now + seconds(900))), ["muse"]);
        lanes.finish(&MUSE, Ok(reading(10.0)), now + seconds(900), 0.5);
        assert_eq!(lanes.states()[0].status, Status::Ready);
        lanes.refresh(Some("deepseek-web"));
        assert_eq!(ids(&lanes.start(now + seconds(901))), ["deepseek-web"]);
        lanes.finish(&web, Ok(reading(10.0)), now + seconds(901), 0.5);
        assert_eq!(ids(&lanes.start(now + seconds(4500))), ["muse"]);
        assert_eq!(ids(&lanes.start(now + seconds(4501))), ["deepseek-web"]);
    }

    #[test]
    fn a_requested_wait_outlasts_a_refresh_and_adds_a_little() {
        let now = Instant::now();
        let saved = Saved::default();
        let wait = |asked, random| {
            let mut timing = Timing::default();
            let failure = Failure {
                wait: Some(seconds(asked)),
                ..Status::RateLimited.into()
            };
            timing.finished(Err(failure), now, now, random);
            timing.refresh();
            timing.due(saved, now) - now
        };
        assert_eq!(wait(20, 0.0), seconds(20));
        assert_eq!(wait(20, 1.0), seconds(22));
        assert_eq!(wait(3600, 1.0), seconds(3605));
    }

    #[test]
    fn each_saved_account_has_its_own_check_and_a_rejected_one_waits_longer() {
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        let key = |key: &str| Credential::new(key.into(), String::new());
        let mut save = |text| credentials.save(None, "deepseek", &key(text)).unwrap();
        let (first, second) = (save("fixture-a"), save("fixture-b"));
        let wanted = |credentials: &Credentials| -> Vec<_> {
            let accounts = credentials.accounts("deepseek").cloned();
            let wanted = |record| Wanted {
                tool: "deepseek",
                check: "deepseek",
                origin: Origin::Saved(record),
            };
            accounts.map(wanted).collect()
        };
        let read = || {
            let provider = Provider::find("deepseek").unwrap();
            Ok(quota(provider, vec![Window::timed(300, 10.0, None)]))
        };
        let states = |lanes: &Lanes| -> Vec<_> {
            let states = lanes.states().into_iter();
            states.map(|state| (state.account, state.status)).collect()
        };
        let now = Instant::now();
        let both = wanted(&credentials);
        let mut lanes = Lanes::default();
        lanes.configure(&both, Saved::default());
        assert_eq!(lanes.start(now).len(), 2);
        lanes.finish(&both[0], Err(Status::Rejected.into()), now, 0.5);
        lanes.finish(&both[1], read(), now, 0.5);
        assert_eq!(
            states(&lanes),
            [
                (Some(first), Status::Rejected),
                (Some(second), Status::Ready)
            ]
        );
        // The other account is still checked on schedule.
        for (minutes, expected) in [(5, &both[..]), (10, &both[1..]), (15, &both[..])] {
            let later = now + seconds(minutes * 60);
            let due = lanes.start(later);
            assert_eq!(due.len(), expected.len());
            for job in due {
                assert!(expected.contains(&job.wanted));
                let result = if job.wanted == both[0] {
                    Err(Status::Rejected.into())
                } else {
                    read()
                };
                lanes.finish(&job.wanted, result, later, 0.5);
            }
        }
        let later = now + seconds(900);

        // An updated credential starts over in the place of the old one.
        let id = credentials.save(Some(first), "deepseek", &key("fixture-c"));
        assert_eq!(id, Ok(first));
        let next = wanted(&credentials);
        lanes.configure(&next, Saved::default());
        assert_eq!(
            states(&lanes),
            [
                (Some(second), Status::Ready),
                (Some(first), Status::Pending)
            ]
        );
        let due = lanes.start(later);
        assert!(due.len() == 1 && due[0].wanted == next[1]);
        // Removing it cancels the check and forgets its answer.
        credentials.remove(first).unwrap();
        lanes.configure(&wanted(&credentials), Saved::default());
        assert!(due[0].cancelled.load(Ordering::Relaxed));
        lanes.finish(&next[1], read(), later, 0.5);
        assert_eq!(states(&lanes), [(Some(second), Status::Ready)]);
    }

    #[test]
    fn the_chart_stays_when_the_account_has_no_name_for_once() {
        let now = Instant::now();
        let mut lanes = Lanes::default();
        lanes.configure(&[AGY], Saved::default());
        let mut read = |named: bool, resets: i64, chart: usize| {
            let reset = Utc::now() + TimeDelta::hours(resets);
            let provider = Provider::find("antigravity").unwrap();
            let mut quota = quota(provider, vec![Window::timed(10_080, 20.0, Some(reset))]);
            quota.accounts = vec![Account {
                key: named.then(|| {
                    AccountIdentity::from_verified_parts(AccountProvider::Antigravity, &["ada"])
                }),
                ..Account::default()
            }];
            let sample = sample(Utc::now(), 10_080, 20.0, Some(reset));
            quota.history = vec![sample; chart].into();
            lanes.refresh(None);
            assert_eq!(lanes.start(now).len(), 1);
            lanes.finish(&AGY, Ok(quota), now, 0.5);
            let shown = lanes.states().remove(0).quota.unwrap();
            let named = shown.accounts.iter().any(|account| account.key.is_some());
            (shown.history.len(), named)
        };
        assert_eq!(read(true, 50, 3), (3, true));
        // Whose reading it is stays open, and the chart stays for the next one too.
        assert_eq!(read(false, 50, 0), (3, false));
        assert_eq!(read(false, 50, 0), (3, false));
        // Another account has other resets, and a name always decides.
        assert_eq!(read(false, 90, 0), (0, false));
        assert_eq!(read(true, 50, 3), (3, true));
        assert_eq!(read(true, 50, 1), (1, true));
        assert_eq!(read(true, 50, 0), (0, true));
    }

    #[test]
    fn review_a_signed_out_accounts_retry_and_refusals_back_off() {
        let now = Instant::now();
        let saved = Saved::default();
        let mut timing = Timing::default();
        for status in [Status::SignedOut, Status::ClineSignedOut] {
            timing.finished(Err(status.into()), now, now, 0.5);
            assert_eq!(timing.due(saved, now), now + seconds(300));
        }
        for intervals in [1, 2, 4, 8, 16, 32, 32] {
            timing.finished(Err(Status::Rejected.into()), now, now, 0.5);
            assert_eq!(timing.due(saved, now), now + seconds(300 * intervals));
        }
        timing.finished(Ok(&reading(10.0)), now, now, 0.5);
        timing.finished(Err(Status::Rejected.into()), now, now, 0.5);
        assert_eq!(timing.due(saved, now), now + seconds(300));
        timing.refresh();
        assert_eq!(timing.due(saved, now), now);
    }

    #[test]
    fn review_a_a_locally_stored_refused_sign_in_eventually_reaches_the_provider() {
        let now = Instant::now();
        let sign_in = Wanted {
            origin: Origin::SignIn,
            ..cli("cline")
        };
        let mut lanes = Lanes::default();
        lanes.configure(std::slice::from_ref(&sign_in), Saved::default());
        assert_eq!(lanes.start(now)[0].refused, None);
        lanes.finish(&sign_in, Err(Failure::refused([7; 32])), now, 0.5);
        let mut sent = Vec::new();
        for minute in 1..=16 {
            let at = now + seconds(60 * minute);
            assert!(lanes.start(at - seconds(1)).is_empty());
            let jobs = lanes.start(at);
            assert_eq!(
                jobs.len(),
                1,
                "the credential file is rechecked at minute {minute}"
            );
            if jobs[0].refused.is_none() {
                sent.push(minute);
            }
            lanes.finish(&sign_in, Err(Failure::refused([7; 32])), at, 0.5);
        }
        assert_eq!(sent, [5, 15]);
    }

    #[test]
    fn a_manual_refresh_bypasses_the_wait_for_a_refused_sign_in() {
        let sign_in = Wanted {
            origin: Origin::SignIn,
            ..cli("cline")
        };
        let now = Instant::now();
        let mut lanes = Lanes::default();
        lanes.configure(std::slice::from_ref(&sign_in), Saved::default());
        assert_eq!(lanes.start(now)[0].refused, None);
        lanes.finish(&sign_in, Err(Failure::refused([7; 32])), now, 0.5);
        assert_eq!(lanes.states()[0].status, Status::SignedOut);
        let later = now + seconds(59);
        assert!(lanes.start(later).is_empty());
        assert_eq!(lanes.wake(later), Some(now + LOOK));
        lanes.refresh(None);
        assert_eq!(lanes.start(later)[0].refused, None);
    }

    #[test]
    fn the_messages_of_opencode_stand_in_only_without_a_reading() {
        let now = Instant::now();
        let online = Wanted {
            origin: Origin::SignIn,
            ..cli("opencode")
        };
        let local = Wanted {
            tool: "opencode",
            ..cli(OPENCODE_LOCAL)
        };
        let mut lanes = Lanes::default();
        lanes.configure(&[online.clone(), local.clone()], Saved::default());
        let shown = |lanes: &Lanes| {
            let states = lanes.states();
            assert_eq!(states.len(), 1);
            states[0].provider.id()
        };
        // The database is not opened before the answer from opencode.ai.
        assert_eq!(ids(&lanes.start(now)), ["opencode"]);
        assert_eq!(shown(&lanes), "opencode");
        lanes.finish(&online, Err(Status::Unavailable.into()), now, 1.0);
        assert_eq!(ids(&lanes.start(now)), [OPENCODE_LOCAL]);
        assert_eq!(shown(&lanes), "opencode");
        lanes.finish(&local, Ok(reading(30.0)), now, 1.0);
        assert_eq!(shown(&lanes), OPENCODE_LOCAL);

        let no_plan = Failure {
            no_plan: true,
            ..Status::NotSetUp.into()
        };
        // A reading ends it, and so does an answer that there is no plan.
        for answer in [Ok(reading(10.0)), Err(no_plan)] {
            lanes.refresh(None);
            let started = ids(&lanes.start(now)).contains(&"opencode");
            assert!(started);
            lanes.finish(&online, answer, now, 1.0);
            lanes.finish(&local, Ok(reading(30.0)), now, 1.0);
            assert_eq!(shown(&lanes), "opencode");
            lanes.refresh(None);
            assert_eq!(ids(&lanes.start(now)), ["opencode"]);
            // The one that isn't needed doesn't wake the queue either.
            assert_eq!(lanes.wake(now), None);
            lanes.finish(&online, Err(Status::SignedOut.into()), now, 1.0);
        }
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
        lanes.refresh(None);
        lanes.finish(&MUSE, Ok(reading(20.0)), now, 0.5);
        assert_eq!(ids(&lanes.start(now)), ["volcengine"]);
        assert!(lanes.start(now).is_empty());

        // Turned off and on again while its check is still ending.
        lanes.finish(&ARK, Ok(reading(20.0)), now, 0.5);
        lanes.configure(&[MUSE], Saved::default());
        assert!(first[0].cancelled.load(Ordering::Relaxed));
        lanes.configure(&[AGY, MUSE], Saved::default());
        assert!(lanes.start(now).is_empty());
        lanes.finish(&AGY, Ok(reading(99.0)), now, 0.5);
        assert_eq!(lanes.states()[0].status, Status::Pending);
        assert!(lanes.states().iter().all(|state| {
            let used = state.quota.as_ref().map(|quota| quota.windows[0].used);
            used != Some(Some(99.0))
        }));
        let again = lanes.start(now);
        assert_eq!(ids(&again), ["antigravity"]);
        // Nothing is left to run or wait for once every tool is off.
        lanes.configure(&[], Saved::default());
        lanes.finish(&AGY, Ok(reading(1.0)), now, 0.5);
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
            lanes.refresh(None);
            assert_eq!(lanes.start(now).len(), 1);
            lanes.finish(&MUSE, result, now, 0.5);
            let state = lanes.states().remove(0);
            (state.status, state.quota.is_some())
        };
        assert_eq!(check(&mut lanes, Ok(reading(40.0))), (Status::Ready, true));
        assert_eq!(
            check(&mut lanes, Err(Status::Unavailable.into())),
            (Status::Unavailable, true)
        );
        // A locked keyring is looked at again after the interval, without quick retries.
        assert_eq!(
            check(&mut lanes, Err(Status::Locked.into())),
            (Status::Locked, true)
        );
        assert_eq!(lanes.wake(now), Some(now + Saved::default().interval()));
        assert_eq!(
            check(&mut lanes, Err(Status::SignedOut.into())),
            (Status::SignedOut, false)
        );
        assert!(lanes.start(now + seconds(299)).is_empty());
        assert_eq!(lanes.wake(now), Some(now + seconds(300)));
        check(&mut lanes, Ok(reading(40.0)));
        assert_eq!(
            check(&mut lanes, Err(Status::NotSetUp.into())),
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

    #[test]
    fn a_longer_interval_keeps_the_readings_it_already_has() {
        let now = Instant::now();
        let every = |minutes| settings(&format!(r#"{{"refresh_minutes":{minutes}}}"#));
        let current = |lanes: &Lanes, minutes| {
            let at = Utc::now() + TimeDelta::minutes(minutes);
            let quota = lanes.states().remove(0).quota.unwrap();
            quota.current(at).is_some()
        };
        let mut lanes = Lanes::default();
        lanes.configure(&[MUSE], every(5));
        lanes.start(now);
        lanes.finish(&MUSE, Ok(reading(40.0)), now, 0.5);
        assert!(current(&lanes, 9) && !current(&lanes, 11));
        lanes.configure(&[MUSE], every(30));
        assert!(current(&lanes, 59) && !current(&lanes, 61));
        // One that was under way when the interval changed.
        lanes.refresh(None);
        lanes.start(now);
        lanes.finish(&MUSE, Ok(reading(50.0)), now, 0.5);
        assert!(current(&lanes, 59));
    }

    #[test]
    fn a_rate_limit_outlasts_a_switch_and_another_credential() {
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        let mut save = |replace, text: &str| {
            let key = Credential::new(text.into(), String::new());
            let id = credentials.save(replace, "deepseek", &key).unwrap();
            let mut accounts = credentials.accounts("deepseek");
            let record = accounts.find(|record| record.id == id).unwrap();
            Wanted {
                tool: "deepseek",
                check: "deepseek",
                origin: Origin::Saved(record.clone()),
            }
        };
        let first = save(None, "fixture-a");
        let Origin::Saved(Record { id, .. }) = first.origin else {
            panic!("a saved key");
        };
        let second = save(Some(id), "fixture-b");
        let one = std::slice::from_ref;
        let limited = || Err(Status::RateLimited.into());
        let now = Instant::now();
        let saved = Saved::default();
        let mut lanes = Lanes::default();
        lanes.configure(one(&first), saved);
        lanes.start(now);
        lanes.finish(&first, limited(), now, 1.0);
        lanes.configure(&[], saved);
        lanes.configure(one(&first), saved);
        lanes.refresh(None);
        assert!(lanes.start(now + seconds(4)).is_empty());
        assert_eq!(lanes.states()[0].status, Status::RateLimited);
        // The next answer doubles the wait, also for the credential after this one.
        assert_eq!(lanes.start(now + seconds(5)).len(), 1);
        lanes.finish(&first, limited(), now, 1.0);
        lanes.configure(one(&second), saved);
        assert!(lanes.start(now + seconds(9)).is_empty());
        assert_eq!(lanes.start(now + seconds(10)).len(), 1);
        // So does an answer that arrives after the switch.
        lanes.configure(&[], saved);
        lanes.finish(&second, limited(), now, 1.0);
        lanes.configure(one(&second), saved);
        assert!(lanes.start(now).is_empty());
        // Another tool isn't held up.
        lanes.configure(&[second.clone(), MUSE], saved);
        assert_eq!(ids(&lanes.start(now)), ["muse"]);
    }

    #[test]
    fn a_check_that_panics_gives_its_place_back() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let mut checks = Checks::new(
            move |job| {
                counted.fetch_add(1, Ordering::Relaxed);
                assert!(job.wanted == ARK, "expected by this test");
                Ok(reading(10.0))
            },
            || (),
        );
        checks.configure(vec![AGY, MUSE, ARK], Saved::default());
        let start = Instant::now();
        let statuses = [Status::Unavailable, Status::Unavailable, Status::Ready];
        while !checks
            .states()
            .iter()
            .map(|state| state.status)
            .eq(statuses)
        {
            assert!(start.elapsed() < seconds(10));
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn a_refresh_ends_after_its_last_check() {
        let (ask, asked) = mpsc::channel();
        let (answer, answers) = mpsc::channel();
        let answers = Mutex::new(answers);
        let mut checks = Checks::new(
            move |job| {
                ask.send(job.wanted.tool).unwrap();
                let works: bool = answers.lock().unwrap().recv().unwrap();
                works
                    .then(|| reading(10.0))
                    .ok_or(Status::Unavailable.into())
            },
            || (),
        );
        assert_eq!(checks.outcome(), Some(false), "Nothing is on");
        checks.configure(vec![AGY, MUSE, ARK], Saved::default());
        let wait = Duration::from_secs(10);
        for expected in [[false, true, false], [false; 3]] {
            checks.refresh(None);
            for works in expected {
                asked.recv_timeout(wait).unwrap();
                assert_eq!(checks.outcome(), None);
                answer.send(works).unwrap();
            }
            let start = Instant::now();
            while checks.outcome().is_none() {
                assert!(start.elapsed() < wait);
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(checks.outcome(), Some(expected.contains(&true)));
        }
    }

    #[test]
    fn one_account_is_checked_again_without_the_others() {
        let now = Instant::now();
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        for key in ["fixture-a", "fixture-b"] {
            let key = Credential::new(key.into(), String::new());
            credentials.save(None, "deepseek", &key).unwrap();
        }
        let saved = credentials.accounts("deepseek").map(|record| Wanted {
            origin: Origin::Saved(record.clone()),
            ..cli("deepseek")
        });
        let [first, second] = &saved.collect::<Vec<_>>()[..] else {
            panic!("two accounts");
        };
        let mut lanes = Lanes::default();
        lanes.configure(&[first.clone(), second.clone()], Saved::default());
        assert_eq!(lanes.start(now).len(), 2);
        for check in [first, second] {
            lanes.finish(check, Ok(reading(10.0)), now, 1.0);
        }
        let again = |lanes: &mut Lanes| lanes.refresh_any(|own| own.slot() == second.slot());
        assert!(lanes.start(now).is_empty() && lanes.asked().is_empty());
        again(&mut lanes);
        assert_eq!(
            lanes.asked(),
            [(Provider::find("deepseek").unwrap(), second.slot())]
        );
        let jobs = lanes.start(now);
        assert!(jobs.len() == 1 && jobs[0].wanted == *second);
        // A second click waits for the check that runs.
        again(&mut lanes);
        assert_eq!(lanes.asked().len(), 1);
        lanes.finish(second, Err(Status::RateLimited.into()), now, 1.0);
        assert!(lanes.asked().is_empty());
        // The provider asked for fewer requests, so nobody waits for one now.
        again(&mut lanes);
        assert!(lanes.asked().is_empty() && lanes.start(now).is_empty());
    }

    /// Waits until every check that was due has ended.
    pub(in crate::windows) fn rest(checks: &mut Checks) {
        // This refresh is for no tool. It is over once the queue has nothing left to do.
        checks.refresh(Some("nothing"));
        let start = Instant::now();
        while checks.outcome().is_none() {
            assert!(start.elapsed() < seconds(10), "A check still runs");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Asks a server on this computer and reads the percentage it returns.
    fn ask(port: u16) -> Result<Quota, Failure> {
        let mut answer = String::new();
        TcpStream::connect(("127.0.0.1", port))
            .and_then(|mut server| server.read_to_string(&mut answer))
            .map_err(|_| Status::Unavailable)?;
        let limited = |_| Status::RateLimited.into();
        answer.parse().map(reading).map_err(limited)
    }

    #[test]
    fn nothing_is_asked_while_off_and_a_change_wakes_the_app_once() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let (wake, wakes) = mpsc::channel();
        let mut checks = Checks::new(
            move |_| ask(port),
            move || {
                let _ = wake.send(());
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
        // A check that nobody answers never ends, and one that has ended was answered.
        let quiet = |checks: &mut Checks| {
            rest(checks);
            server.accept().is_err()
        };
        let woken = |count| {
            for _ in 0..count {
                wakes.recv_timeout(seconds(10)).unwrap();
            }
            wakes.try_recv().is_err()
        };
        checks.configure(Vec::new(), Saved::default());
        checks.refresh(None);
        assert!(checks.messages.is_none() && quiet(&mut checks));

        checks.configure(vec![MUSE], Saved::default());
        answer("35");
        settle(&checks, Status::Ready);
        // One for the waiting row, one for the reading and one for the refresh here.
        assert!(quiet(&mut checks) && woken(3));
        checks.configure(vec![MUSE], Saved::default());
        assert!(quiet(&mut checks) && woken(1));

        checks.refresh(None);
        answer("slow down");
        settle(&checks, Status::RateLimited);
        assert!(checks.states()[0].quota.is_some());
        checks.refresh(None);
        assert!(quiet(&mut checks));

        checks.configure(Vec::new(), Saved::default());
        checks.refresh(None);
        assert!(quiet(&mut checks) && checks.states().is_empty());
    }

    #[test]
    fn closing_cancels_a_running_check() {
        let (started, running) = mpsc::channel();
        let (ended, stopped) = mpsc::channel();
        let mut checks = Checks::new(
            move |job| {
                started.send(()).unwrap();
                while !job.cancelled.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
                ended.send(()).unwrap();
                Err(Status::Unavailable.into())
            },
            || (),
        );
        checks.configure(vec![AGY], Saved::default());
        running.recv_timeout(seconds(10)).unwrap();
        drop(checks);
        stopped.recv_timeout(seconds(10)).unwrap();
    }
}
