//! Takes readings on a thread of its own while someone looks at them, and exchanges them with a
//! Hub. The thread ends some time after the last look, unless this device shares its readings.

use super::{Process, Reading, Sampler, storage};
use crate::hub_endpoint::{Endpoint, read_json};
use reqwest::{Client, Method, header};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// A surface that didn't ask for this long isn't seen any more.
const WATCHED: Duration = Duration::from_millis(2500);
const EACH: Duration = Duration::from_millis(1000);
const RANK_EACH: Duration = Duration::from_millis(2850);
const ASK_EACH: Duration = Duration::from_millis(4900);
const SHARE_EACH: Duration = Duration::from_millis(9500);
/// While nobody looks at the devices of the Hub.
const SHARE_UNWATCHED: Duration = Duration::from_millis(29_500);
/// The thread waits this long for another look before it ends.
const REST: Duration = Duration::from_secs(15);
const PATIENCE: Duration = Duration::from_millis(4500);
const HISTORY: i64 = 15 * 60 * 1000;
const MOST_POINTS: usize = 900;
const MOST_DEVICES: usize = 128;
/// Older readings of other devices say nothing about now.
const FRESH: i64 = 45_000;
const MOST_BYTES: usize = 256 * 1024;

/// What a surface needs besides processor, memory and network.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Need {
    pub io: bool,
    pub processes: bool,
    /// The readings of the other devices.
    pub fleet: bool,
    /// Only how full the disk is, which changes slowly.
    pub storage_only: bool,
}

impl Need {
    fn each(self) -> Duration {
        if self.storage_only {
            storage::EACH
        } else {
            EACH
        }
    }
}

/// This device, and the Hub it uses.
#[derive(Clone)]
pub(crate) struct Binding {
    pub device: String,
    pub hub: Option<Endpoint>,
    pub share: bool,
}

impl Binding {
    fn target(&self) -> (&str, Option<(&str, &header::HeaderValue, usize)>) {
        let hub = self.hub.as_ref();
        let hub = hub.map(|hub| (hub.stream.as_str(), &hub.authorization, hub.choice()));
        (&self.device, hub)
    }
}

struct Watcher {
    need: Need,
    until: Instant,
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
pub(crate) struct State {
    binding: Option<Binding>,
    /// Changes with the device and the Hub, after which nothing before counts.
    pub generation: u64,
    histories: HashMap<String, VecDeque<Reading>>,
    /// Whether the last reading of this device could be taken.
    fresh: bool,
    remote: Vec<String>,
    /// The list, and its number.
    pub processes: Arc<[Process]>,
    pub revision: u64,
    failures: HashSet<Method>,
    unwatched: bool,
    watchers: HashMap<u64, Watcher>,
    running: bool,
}

impl State {
    pub(crate) fn device(&self) -> &str {
        self.binding.as_ref().map_or("", |binding| &binding.device)
    }

    /// The readings of a device, the newest last.
    pub(crate) fn history(&self, device: &str) -> Option<&VecDeque<Reading>> {
        self.histories.get(device)
    }

    /// The newest reading of this device.
    pub(crate) fn local(&self) -> Option<&Reading> {
        let history = self.history(self.device()).filter(|_| self.fresh)?;
        history.back()
    }

    /// The other devices with a reading that still counts.
    pub(crate) fn remote(&self) -> impl Iterator<Item = (&str, &Reading)> {
        let now = chrono::Utc::now().timestamp_millis();
        self.remote.iter().filter_map(move |id| {
            let reading = self.histories.get(id)?.back()?;
            (now - reading.at < FRESH).then_some((id.as_str(), reading))
        })
    }

    /// Whether the last exchange with the Hub failed.
    pub(crate) fn failed(&self) -> bool {
        !self.failures.is_empty()
    }

    fn need(&self, now: Instant) -> Option<Need> {
        let needs = self.watchers.values().filter(|watcher| watcher.until > now);
        needs.map(|watcher| watcher.need).reduce(|a, b| Need {
            io: a.io || b.io,
            processes: a.processes || b.processes,
            fleet: a.fleet || b.fleet,
            storage_only: a.storage_only && b.storage_only,
        })
    }

    fn record(&mut self, device: &str, reading: Reading, own: bool) {
        let history = self.histories.entry(device.to_owned()).or_default();
        let last = history.back().map(|last| last.at);
        if last.is_some_and(|last| reading.at - last < 500) {
            return;
        }
        history.push_back(reading);
        // The line of another device glides in from the reading before, so one more stays.
        let ahead = usize::from(!own);
        let end = history[history.len().saturating_sub(1 + ahead)].at;
        while history.len() > MOST_POINTS
            || history
                .get(ahead)
                .is_some_and(|reading| reading.at < end - HISTORY)
        {
            history.pop_front();
        }
    }

    fn forget_old(&mut self) {
        let oldest = chrono::Utc::now().timestamp_millis() - HISTORY;
        self.histories
            .retain(|_, history| history.back().is_some_and(|last| last.at >= oldest));
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// Tells the thread that something else is wanted.
    changed: Notify,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

/// The monitor of this device. All surfaces share one.
#[derive(Clone, Default)]
pub(crate) struct Monitor(Arc<Shared>);

impl Monitor {
    /// Tells which device and which Hub this is about, or that the monitor is off.
    pub(crate) fn bind(&self, binding: Option<Binding>) {
        let mut state = self.0.lock();
        let target = state.binding.as_ref().map(Binding::target);
        if target != binding.as_ref().map(Binding::target) {
            let watchers = std::mem::take(&mut state.watchers);
            *state = State {
                generation: state.generation + 1,
                revision: state.revision,
                running: state.running,
                watchers: if binding.is_some() {
                    watchers
                } else {
                    HashMap::new()
                },
                ..State::default()
            };
        } else if state.binding.as_ref().map(|binding| binding.share)
            == binding.as_ref().map(|binding| binding.share)
        {
            return;
        }
        state.failures.remove(&Method::PUT);
        state.unwatched = false;
        let shares = binding.as_ref().is_some_and(|binding| binding.share);
        state.binding = binding;
        self.0.changed.notify_one();
        if shares {
            self.start(&mut state);
        }
    }

    /// The name of this device.
    pub(crate) fn device(&self) -> String {
        self.0.lock().device().to_owned()
    }

    /// Looks at the readings. `wake` is called with every new one, as long as the surface with
    /// this key keeps looking.
    pub(crate) fn look<T>(
        &self,
        key: u64,
        need: Need,
        wake: impl FnOnce() -> Arc<dyn Fn() + Send + Sync>,
        see: impl FnOnce(&State) -> T,
    ) -> Option<T> {
        let mut state = self.0.lock();
        state.binding.as_ref()?;
        // It looks again with the next reading.
        let until = Instant::now() + WATCHED + need.each() - EACH;
        let before = state.need(Instant::now());
        match state.watchers.get_mut(&key) {
            Some(watcher) => (watcher.need, watcher.until) = (need, until),
            None => {
                let wake = wake();
                state.watchers.insert(key, Watcher { need, until, wake });
            }
        }
        if state.need(Instant::now()) != before {
            self.0.changed.notify_one();
        }
        self.start(&mut state);
        Some(see(&state))
    }

    /// The surface with this key is gone.
    pub(crate) fn leave(&self, key: u64) {
        self.0.lock().watchers.remove(&key);
    }

    fn start(&self, state: &mut State) {
        if state.running {
            return;
        }
        let shared = Arc::clone(&self.0);
        let thread = std::thread::Builder::new().name("system-monitor".into());
        let started = thread.spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => {
                    let tasks = tokio::task::LocalSet::new();
                    tasks.block_on(&runtime, run(shared));
                }
                Err(_) => shared.lock().running = false,
            }
        });
        state.running = started.is_ok();
    }
}

/// When each thing was done last.
#[derive(Default)]
struct Last {
    sample: Option<Instant>,
    rank: Option<Instant>,
    asked: Option<Instant>,
    shared: Option<Instant>,
    seen: Option<Instant>,
    /// Whether the last reading could know how full the disk is.
    disk: bool,
}

fn due(last: Option<Instant>, each: Duration, now: Instant) -> bool {
    last.is_none_or(|last| now.duration_since(last) >= each)
}

async fn run(shared: Arc<Shared>) {
    let mut sampler = None;
    let mut last = Last {
        seen: Some(Instant::now()),
        ..Last::default()
    };
    let mut generation = shared.lock().generation;
    let mut shares = false;
    let mut requests = Requests::default();
    loop {
        let now = Instant::now();
        let (need, binding, unwatched) = {
            let mut state = shared.lock();
            state.watchers.retain(|_, watcher| watcher.until > now);
            let need = state.need(now);
            let share = state.binding.as_ref().is_some_and(|binding| binding.share);
            if state.generation != generation || share != shares {
                if state.generation != generation {
                    last.asked = None;
                    requests.stop(&Method::GET);
                }
                requests.stop(&Method::PUT);
                (generation, shares) = (state.generation, share);
                (last.shared, last.sample) = (None, None);
            }
            if need.is_some() {
                last.seen = Some(now);
            }
            if state.binding.is_none() || !share && need.is_none() && due(last.seen, REST, now) {
                // Whoever looks next starts another thread.
                state.running = false;
                return;
            }
            (need, state.binding.clone(), state.unwatched)
        };
        let Some(binding) = binding else { return };
        let hub = binding.hub.as_ref();
        let share_each = if unwatched {
            SHARE_UNWATCHED
        } else {
            SHARE_EACH
        };
        let publishes = binding.share && hub.is_some() && due(last.shared, share_each, now);
        // Until the disk answered, the next reading comes soon.
        let slow = last.disk && need.is_some_and(|need| need.storage_only);
        let each = if slow { storage::EACH } else { EACH };
        let samples = need.is_some() && due(last.sample, each, now);
        if samples || publishes {
            let sampler = sampler.get_or_insert_with(Sampler::new);
            let io = publishes || need.is_some_and(|need| need.io);
            // The first figures of the processor and the network need one before them.
            if last.sample.is_none() {
                sampler.sample(io);
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            last.disk = sampler.knows_storage();
            let reading = sampler.sample(io);
            last.sample = Some(now);
            if publishes {
                last.shared = Some(now);
                let row = reading.shared(&binding.device);
                if let (Some(hub), Some(row)) = (hub, row) {
                    requests.send(&shared, hub, Method::PUT, Some(row), generation);
                }
            }
            let ranks = need.is_some_and(|need| need.processes);
            let processes = (ranks && due(last.rank, RANK_EACH, now)).then(|| sampler.processes());
            if processes.is_some() {
                last.rank = Some(now);
            } else if !ranks && last.rank.is_some() && due(last.rank, 2 * RANK_EACH, now) {
                last.rank = None;
                sampler.forget_processes();
            }
            let mut state = shared.lock();
            if state.generation == generation {
                state.fresh = reading.total > 0.0;
                state.record(&binding.device, reading, true);
                state.forget_old();
                if let Some(processes) = processes {
                    state.processes = processes.into();
                    state.revision += 1;
                } else if last.rank.is_none() {
                    state.processes = Arc::default();
                }
            }
        }
        if let Some(hub) = hub.filter(|_| need.is_some_and(|need| need.fleet))
            && due(last.asked, ASK_EACH, now)
        {
            last.asked = Some(now);
            requests.send(&shared, hub, Method::GET, None, generation);
        }
        if samples {
            let wakes: Vec<_> = {
                let state = shared.lock();
                let watchers = state.watchers.values();
                watchers.map(|watcher| Arc::clone(&watcher.wake)).collect()
            };
            for wake in wakes {
                wake();
            }
        }
        // Without anyone who looks, only the next share is worth waking up for.
        let next = match (need, last.sample, last.shared) {
            (Some(need), Some(sample), shared) if last.disk => {
                let next = sample + need.each();
                // Other devices don't wait for a slow reading of this one.
                let share = shared.filter(|_| binding.share && hub.is_some());
                share.map_or(next, |shared| next.min(shared + share_each))
            }
            (Some(_), Some(sample), _) => sample + EACH,
            (None, _, Some(shared)) if binding.share => shared + share_each,
            _ => Instant::now() + EACH,
        };
        let wait = next.saturating_duration_since(Instant::now());
        tokio::select! {
            () = tokio::time::sleep(wait.max(Duration::from_millis(20))) => (),
            () = shared.changed.notified() => (),
        }
    }
}

/// At most one request of each kind is under way.
#[derive(Default)]
struct Requests {
    running: HashMap<Method, tokio::task::JoinHandle<()>>,
    client: Option<Client>,
}

impl Drop for Requests {
    fn drop(&mut self) {
        self.running.values().for_each(|request| request.abort());
    }
}

impl Requests {
    fn stop(&mut self, method: &Method) {
        if let Some(request) = self.running.remove(method) {
            request.abort();
        }
        self.client = None;
    }

    fn send(
        &mut self,
        shared: &Arc<Shared>,
        hub: &Endpoint,
        method: Method,
        body: Option<Value>,
        generation: u64,
    ) {
        let running = self.running.get(&method);
        if running.is_some_and(|request| !request.is_finished()) {
            return;
        }
        if self.client.is_none() {
            self.client = client(hub);
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let (shared, hub, kind) = (Arc::clone(shared), hub.clone(), method.clone());
        let request = tokio::task::spawn_local(async move {
            let exchange = exchange(&client, &hub, method.clone(), body);
            let answer = tokio::time::timeout(PATIENCE, exchange).await;
            let mut state = shared.lock();
            if state.generation != generation {
                return;
            }
            let understood = match answer {
                Ok(Some(answer)) => state.take(&method, &answer),
                _ => false,
            };
            if understood {
                state.failures.remove(&method);
            } else {
                state.failures.insert(method);
            }
        });
        self.running.insert(kind, request);
    }
}

impl State {
    /// Reads an answer of the Hub. Returns whether it made sense.
    fn take(&mut self, method: &Method, answer: &Value) -> bool {
        if *method == Method::PUT {
            self.unwatched = answer["watched"] == false;
            return true;
        }
        let Some(rows) = answer["devices"].as_array() else {
            return false;
        };
        let now = chrono::Utc::now().timestamp_millis();
        let own = self.device().to_owned();
        self.remote.clear();
        for row in rows.iter().take(MOST_DEVICES) {
            let age = row["ageMs"]
                .as_f64()
                .filter(|age| (0.0..FRESH as f64).contains(age));
            let Some((age, (device, mut reading))) = age.zip(Reading::parse(row)) else {
                continue;
            };
            if device == own || self.remote.contains(&device) {
                continue;
            }
            reading.at = now - age as i64;
            self.record(&device, reading, false);
            self.remote.push(device);
        }
        true
    }
}

fn client(hub: &Endpoint) -> Option<Client> {
    #[cfg(desktop)]
    let client = crate::outbound::current().hub_client(&hub.stream);
    #[cfg(not(desktop))]
    let client = {
        let _ = hub;
        Client::builder().no_proxy()
    };
    // The secret goes to no other place than the Hub.
    let client = client.redirect(reqwest::redirect::Policy::none());
    client.connect_timeout(PATIENCE).build().ok()
}

async fn exchange(
    client: &Client,
    hub: &Endpoint,
    method: Method,
    body: Option<Value>,
) -> Option<Value> {
    let mut request = client
        .request(method, hub.resource(&["system"]))
        .header(header::AUTHORIZATION, hub.authorization.clone());
    if let Some(body) = body {
        request = request
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.to_string());
    }
    let mut answer = request.send().await.ok()?;
    if !answer.status().is_success() {
        return None;
    }
    read_json(&mut answer, MOST_BYTES).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn reading(at: i64) -> Reading {
        Reading {
            at,
            ram: 1.0,
            total: 2.0,
            ..Reading::default()
        }
    }

    fn binding(device: &str) -> Binding {
        Binding {
            device: device.into(),
            hub: None,
            share: false,
        }
    }

    #[test]
    #[cfg(desktop)]
    fn the_monitor_follows_the_addresses_of_the_connection() {
        let monitor = Monitor::default();
        let one = Endpoint::new("http://192.168.1.23:17321", "generated-secret").unwrap();
        let second = "http://100.64.0.1:17321";
        let both = [one.clone(), one.clone()].map(|hub| hub.with_second(second).unwrap());
        let bind = |hub: &Endpoint| {
            monitor.bind(Some(Binding {
                hub: Some(hub.clone()),
                ..binding("own")
            }));
            let state = monitor.0.lock();
            let bound = state.binding.as_ref().unwrap().hub.as_ref().unwrap();
            (bound.choice() == hub.choice(), state.generation)
        };
        assert_eq!(bind(&one), (true, 1));
        // A copy with one address would send the secret there without proof.
        assert_eq!(bind(&both[0]), (true, 2));
        assert_eq!(bind(&both[0].clone()), (true, 2));
        assert_eq!(bind(&both[1]), (true, 3));
    }

    #[test]
    fn a_history_has_the_last_fifteen_minutes() {
        let mut state = State::default();
        for second in 0..1000 {
            state.record("own", reading(second * 1000), true);
            state.record("other", reading(second * 5000), false);
        }
        // Two readings in the same moment are one.
        state.record("own", reading(999 * 1000 + 100), true);
        let own = state.history("own").unwrap();
        assert_eq!((own.len(), own.back().unwrap().at), (900, 999_000));
        let other = state.history("other").unwrap();
        // One more than fits, because the line comes in from it.
        assert_eq!(other.len(), 183);
        assert!(other[1].at >= other[181].at - HISTORY);
    }

    #[test]
    fn a_hub_tells_about_the_other_devices() {
        let mut state = State {
            binding: Some(binding("own")),
            ..State::default()
        };
        let row = |device: &str, age: Value| json!({"deviceId": device, "ram": 1, "total": 2, "cpu": 5, "ageMs": age});
        let answer = json!({"devices": [
            row("own", json!(0)), row("b", json!(1000)), row("old", json!(45000)),
            row("bad", json!("x")), row("b", json!(5)), {"deviceId": "c"},
        ]});
        assert!(state.take(&Method::GET, &answer));
        let remote: Vec<_> = state
            .remote()
            .map(|(id, reading)| (id, reading.cpu))
            .collect();
        assert_eq!(remote, [("b", Some(5.0))]);
        assert!(!state.take(&Method::GET, &json!({"devices": 1})));
        assert!(state.take(&Method::PUT, &json!({"ok": true, "watched": false})));
        assert!(state.unwatched);
        assert!(state.take(&Method::PUT, &json!({"ok": true})) && !state.unwatched);
    }

    /// Two devices with a Hub between them.
    #[cfg(desktop)]
    #[test]
    fn a_device_sees_what_another_one_shares() {
        let settings = crate::hub::HubSettings::new("127.0.0.1:0", "a-shared-secret".into());
        let hub = crate::hub::Hub::start(settings.unwrap()).unwrap();
        let bind = |monitor: &Monitor, device: &str, share| {
            monitor.bind(Some(Binding {
                device: device.into(),
                hub: hub.endpoint(),
                share,
            }));
        };
        let (tower, laptop) = (Monitor::default(), Monitor::default());
        bind(&tower, "tower", true);
        bind(&laptop, "laptop", false);
        let need = Need {
            fleet: true,
            ..Need::default()
        };
        let start = Instant::now();
        let seen = loop {
            let wake = || -> Arc<dyn Fn() + Send + Sync> { Arc::new(|| ()) };
            let seen = laptop.look(1, need, wake, |state| {
                assert!(!state.failed());
                let mut remote = state.remote();
                remote.next().map(|(id, row)| (id.to_owned(), row.clone()))
            });
            // The first reading of a computer has nothing to compare the processor with.
            if let Some(seen) = seen.unwrap().filter(|(_, row)| row.cpu.is_some()) {
                break seen;
            }
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(seen.0, "tower");
        assert!(seen.1.ram > 0.0);
        // Nobody else hears about the one that shares nothing.
        assert!(tower.0.lock().remote.is_empty());
    }

    #[test]
    fn it_runs_only_while_someone_looks() {
        let monitor = Monitor::default();
        let woken = Arc::new(AtomicUsize::new(0));
        let look = |need| {
            let woken = Arc::clone(&woken);
            let wake = move || {
                let wake: Arc<dyn Fn() + Send + Sync> =
                    Arc::new(move || _ = woken.fetch_add(1, Ordering::Relaxed));
                wake
            };
            monitor.look(1, need, wake, |state| {
                (
                    state.local().cloned(),
                    state.processes.len(),
                    state.generation,
                )
            })
        };
        // It is off.
        assert!(look(Need::default()).is_none());
        assert!(!monitor.0.lock().running);
        monitor.bind(Some(binding("own")));
        assert!(!monitor.0.lock().running, "Nobody looks yet");
        let need = Need {
            processes: true,
            ..Need::default()
        };
        let start = Instant::now();
        let first = loop {
            let (local, processes, generation) = look(need).unwrap();
            if let Some(local) = local.filter(|local| processes > 0 && local.cpu.is_some()) {
                break (local, generation);
            }
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(first.0.read.is_none());
        assert!(woken.load(Ordering::Relaxed) > 0);
        // Another device starts over.
        monitor.bind(Some(binding("renamed")));
        let (local, processes, generation) = look(need).unwrap();
        assert!(generation > first.1 && local.is_none() && processes == 0);
        // It ends when the monitor is turned off.
        monitor.bind(None);
        let start = Instant::now();
        while monitor.0.lock().running {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(look(need).is_none());
    }
}
