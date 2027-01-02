//! What other devices share of their sessions and projects, for the Dashboard and the recap.

use super::{Client, Endpoint, MAX_FRAME, get_json, projects};
use crate::hub::fixed_ranges::read::{
    Manifest, NamedRange, Page, READ_MANIFEST_BYTES, READ_PAGE_BYTES,
};
use crate::hub::history::parse_date;
use crate::hub::projects::{ProjectReport, active_period};
use crate::projects::ProjectRange;
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;
use tokio::sync::watch;

const WAIT: Duration = Duration::from_secs(60);
/// More than any device sends of a month.
const MAX_SESSIONS: usize = 100_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub devices: Vec<String>,
    pub range: ProjectRange,
    /// Today on this computer.
    pub day: NaiveDate,
    /// Changes with what the devices sent.
    pub version: u64,
    /// Goes up to ask for the same again.
    pub attempt: u8,
}

impl Request {
    /// Whether both ask for the same, whatever the devices sent since.
    pub(crate) fn same_choice(&self, other: &Self) -> bool {
        (&self.devices, self.range, self.day) == (&other.devices, other.range, other.day)
    }
}

/// The sessions and the projects that a device shared for a range.
#[derive(Clone)]
pub(crate) struct DeviceWork {
    pub device: String,
    pub sessions: BTreeMap<String, Value>,
    pub projects: ProjectReport,
    /// Whether the device used more than its sessions tell.
    pub incomplete: bool,
}

pub(crate) type Reply = (Request, Result<Vec<Arc<DeviceWork>>, &'static str>);

/// What is kept until the device sends something new.
type Known = BTreeMap<String, ((ProjectRange, NaiveDate, String), Arc<DeviceWork>)>;

/// Reads from a Hub on its own thread until it is dropped.
pub(crate) struct Reader {
    requests: watch::Sender<Option<Request>>,
    replies: mpsc::Receiver<Reply>,
}

impl Reader {
    pub(crate) fn start(endpoint: Endpoint, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (requests, receiver) = watch::channel(None);
        let (sender, replies) = mpsc::channel();
        thread::Builder::new()
            .name("token-monitor-device-work".to_owned())
            .spawn(move || {
                let client = crate::outbound::current()
                    .hub_client(&endpoint.stream)
                    .connect_timeout(Duration::from_secs(8))
                    .build();
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let (Ok(client), Ok(runtime)) = (client, runtime) {
                    runtime.block_on(receive(&client, &endpoint, receiver, sender, &wake));
                }
            })?;
        Ok(Self { requests, replies })
    }

    pub(crate) fn ask(&self, request: Request) {
        self.requests.send_replace(Some(request));
    }

    pub(crate) fn reply(&self) -> Option<Reply> {
        self.replies.try_iter().last()
    }
}

/// Waits for another choice. Newer usage of the same devices doesn't stop an answer, so that
/// steady updates can't hold it back. Returns `false` when nobody asks any more.
async fn other_choice(requests: &mut watch::Receiver<Option<Request>>, request: &Request) -> bool {
    loop {
        if requests.changed().await.is_err() {
            return false;
        }
        let next = requests.borrow();
        if next.as_ref().is_some_and(|next| !next.same_choice(request)) {
            return true;
        }
    }
}

async fn receive(
    client: &Client,
    endpoint: &Endpoint,
    mut requests: watch::Receiver<Option<Request>>,
    replies: mpsc::Sender<Reply>,
    wake: &impl Fn(),
) {
    let mut known = Known::new();
    let mut answered = None;
    loop {
        let request = requests.borrow_and_update().clone();
        let Some(request) = request.filter(|request| answered.as_ref() != Some(request)) else {
            if requests.changed().await.is_err() {
                return;
            }
            continue;
        };
        let result = tokio::select! {
            biased;
            open = other_choice(&mut requests, &request) => {
                if open {
                    continue;
                }
                return;
            }
            result = tokio::time::timeout(
                WAIT,
                load(client, endpoint, &request, &mut known, Utc::now()),
            ) => result.unwrap_or(Err("The Hub did not provide the report.")),
        };
        answered = Some(request.clone());
        if replies.send((request, result)).is_err() {
            return;
        }
        wake();
    }
}

async fn load(
    client: &Client,
    endpoint: &Endpoint,
    request: &Request,
    known: &mut Known,
    now: DateTime<Utc>,
) -> Result<Vec<Arc<DeviceWork>>, &'static str> {
    let payload: Value =
        get_json(client, endpoint, endpoint.resource(&["devices"]), MAX_FRAME).await?;
    let devices = payload["devices"]
        .as_array()
        .ok_or("The Hub did not provide its device reports.")?;
    known.retain(|id, _| request.devices.contains(id));
    let mut found = Vec::new();
    for id in &request.devices {
        let mut same = devices
            .iter()
            .filter(|device| device["deviceId"].as_str() == Some(id));
        let (Some(device), None) = (same.next(), same.next()) else {
            continue;
        };
        let active = ["today", "month"].map(|key| active_period(device, key, now).is_some());
        let stamp = device["updatedAt"].as_str().unwrap_or_default();
        let key = (request.range, request.day, format!("{active:?} {stamp}"));
        if let Some((_, work)) = known.get(id).filter(|(held, _)| *held == key) {
            found.push(Arc::clone(work));
            continue;
        }
        let source = Source {
            client,
            endpoint,
            id,
            device,
        };
        let work = Arc::new(source.read(request, now).await);
        if !work.incomplete {
            known.insert(id.clone(), (key, Arc::clone(&work)));
        }
        found.push(work);
    }
    Ok(found)
}

struct Source<'a> {
    client: &'a Client,
    endpoint: &'a Endpoint,
    id: &'a str,
    device: &'a Value,
}

impl Source<'_> {
    async fn read(&self, request: &Request, now: DateTime<Utc>) -> DeviceWork {
        let work = match request.range {
            ProjectRange::Today => self.period("today", request, now).await,
            // A device sends the sessions of the month at most.
            ProjectRange::Month | ProjectRange::AllTime => self.period("month", request, now).await,
            range => {
                let named = match range {
                    ProjectRange::Yesterday => NamedRange::Yesterday,
                    ProjectRange::Week => NamedRange::Week,
                    ProjectRange::Last7 => NamedRange::Last7,
                    _ => NamedRange::Last30,
                };
                self.pages(range, Some(named), request.day, now).await
            }
        };
        let missing = || DeviceWork {
            device: self.id.to_owned(),
            sessions: BTreeMap::new(),
            projects: ProjectReport {
                incomplete: true,
                ..ProjectReport::default()
            },
            incomplete: true,
        };
        let work = work.filter(|work| work.sessions.len() <= MAX_SESSIONS);
        let mut work = work.unwrap_or_else(missing);
        if request.range == ProjectRange::AllTime {
            let period = active_period(self.device, "allTime", now).unwrap_or(&Value::Null);
            work.projects = self.projects("allTime", period).await;
        }
        work
    }

    fn work(&self, sessions: BTreeMap<String, Value>, projects: ProjectReport) -> DeviceWork {
        DeviceWork {
            device: self.id.to_owned(),
            sessions,
            projects,
            incomplete: false,
        }
    }

    async fn projects(&self, key: &str, period: &Value) -> ProjectReport {
        let source = (self.id, self.device);
        projects::of_device(self.client, self.endpoint, source, (key, period)).await
    }

    /// Today or the month, in the report of the device or on the pages that it left out of it.
    async fn period(&self, key: &str, request: &Request, now: DateTime<Utc>) -> Option<DeviceWork> {
        let Some(period) = active_period(self.device, key, now) else {
            // The device reported nothing since then.
            return Some(self.work(BTreeMap::new(), ProjectReport::default()));
        };
        let omitted = &self.device["sessionDetailsOmitted"][key];
        if omitted.as_u64().unwrap_or(0) > 0 {
            let range = if key == "today" {
                ProjectRange::Today
            } else {
                ProjectRange::Month
            };
            return self.pages(range, None, request.day, now).await;
        }
        let sessions = period["sessions"].as_object();
        let rows = sessions
            .map(|rows| rows.clone().into_iter().collect())
            .unwrap_or_default();
        let mut work = self.work(rows, self.projects(key, period).await);
        work.incomplete = sessions.is_none() && period["totalTokens"].as_u64().unwrap_or(0) > 0;
        Some(work)
    }

    async fn pages(
        &self,
        range: ProjectRange,
        named: Option<NamedRange>,
        today: NaiveDate,
        now: DateTime<Utc>,
    ) -> Option<DeviceWork> {
        let window = &self.device["periodWindows"]["today"]["key"];
        let producer_day = window.as_str().and_then(parse_date)?;
        // A device in another time zone can have another day.
        let active = active_period(self.device, "today", now).is_some();
        let today = if active { producer_day } else { today };
        let bounds = range.bounds(today)?;
        let mut url = self.endpoint.resource(&["fixed-ranges"]);
        url.query_pairs_mut()
            .append_pair("deviceId", self.id)
            .append_pair("daily", "1");
        let index = get_json(self.client, self.endpoint, url.clone(), READ_MANIFEST_BYTES);
        let index: Manifest = index.await.ok()?;
        url.query_pairs_mut()
            .append_pair("revision", index.revision());
        let shares_projects = self.device["projectsEnabled"] != false;
        let mut window = index.window(producer_day, shares_projects, bounds, named)?;
        for number in window.pages() {
            let mut url = url.clone();
            url.query_pairs_mut()
                .append_pair("page", &number.to_string());
            let page = get_json(self.client, self.endpoint, url, READ_PAGE_BYTES);
            let page: Page = page.await.ok()?;
            window.include(number, page)?;
        }
        let (sessions, mut projects, used) = window.finish()?;
        projects.incomplete |= !shares_projects && used > 0;
        Some(self.work(sessions, projects))
    }
}

#[cfg(all(test, desktop))]
pub(crate) mod tests {
    use super::*;
    use crate::history::{DailyTotal, SessionCount, SessionDay, SessionFacts, SharedDays};
    use crate::hub::fixed_ranges::outbound::TurnState;
    use crate::hub::{Hub, HubSettings};
    use crate::hub_client::{
        Connection, Offer, SessionSource, Sessions, Status, Titles, UploadStatus,
    };
    use crate::session_activity::{Context, PromptCache, Setup, State};
    use crate::usage::{DevicesWork, Snapshot, Tool, core_counts};
    use chrono::{Datelike, Days, Local, SecondsFormat, TimeDelta};
    use serde_json::json;
    use std::time::Instant;

    const SECRET: &str = "generated-device-work-secret";

    fn facts(at: DateTime<Utc>, unpriced: u64, project: &str) -> SessionFacts {
        SessionFacts {
            started_ms: Some((at - TimeDelta::hours(1)).timestamp_millis()),
            last_active_ms: Some(at.timestamp_millis()),
            parent: None,
            usd: 0.5,
            unpriced,
            models: [
                ("gpt-6".to_owned(), 90),
                ("C:/private/model".to_owned(), 10),
            ]
            .into(),
            project: Some(project.to_owned()),
            ..SessionFacts::default()
        }
    }

    /// 100 tokens of a session that ran every day, and 100 of one that it started each day.
    fn day(date: NaiveDate, now: DateTime<Utc>) -> SessionDay {
        let at = now - (Local::now().date_naive() - date);
        let session = |identity: u8, parent: Option<u8>| SessionCount {
            tool: Tool::Codex,
            identity: [identity; 32],
            title_key: Some([identity; 32]),
            tokens: 100,
            facts: SessionFacts {
                parent: parent.map(|parent| [parent; 32]),
                ..facts(at, 20, if identity == 200 { "Shop" } else { "docs" })
            },
        };
        let back = (Local::now().date_naive() - date).num_days() as u8;
        SessionDay {
            totals: DailyTotal::new(date, core_counts(200, 0)),
            sessions: vec![session(200, None), session(back, Some(200))],
        }
    }

    pub(crate) fn offer([details, projects, titles]: [bool; 3], now: DateTime<Utc>) -> Offer {
        let today = Local::now().date_naive();
        let used = |tokens: u64| json!({"totalTokens": tokens, "costUsd": 1, "clients": {"codex": tokens}});
        let end = |days| (now + TimeDelta::days(days)).to_rfc3339();
        let mut summary = json!({
            "deviceId": "laptop", "hostname": "Laptop", "projectsEnabled": false,
            "updatedAt": now.to_rfc3339_opts(SecondsFormat::Millis, true),
            "periods": {"today": used(200), "month": used(400), "allTime": used(900)},
            "periodWindows": {
                "today": {"key": today, "endsAt": end(1)},
                "month": {"key": today.format("%Y-%m").to_string(), "endsAt": end(31)},
            },
        });
        let mut all = ProjectReport::default();
        for (label, tokens) in [("Shop", 600), ("docs", 300)] {
            let mut project = crate::hub::projects::Project::of(label).unwrap();
            project.tokens = tokens;
            project.clients.insert("codex".into(), tokens);
            all.add(project);
        }
        if projects {
            crate::hub_wire::add_projects(&mut summary, Some(&all), details);
        }
        let prior = (1..=30).rev().map(|back| day(today - Days::new(back), now));
        let turn = TurnState {
            state: State::Running,
            finished: false,
            seen_ms: Some(now.timestamp_millis()),
            context: Context::new(50, 200),
            setup: Setup {
                model: Some("GPT-6".into()),
                effort: Some("high".into()),
            },
            cache: Some(PromptCache {
                used_ms: now.timestamp_millis(),
                seconds: 3600,
            }),
        };
        let source = SessionSource {
            today: day(today, now),
            days: Arc::new(SharedDays {
                prior: prior.collect(),
                ..SharedDays::default()
            }),
            connection: uuid::Uuid::new_v4(),
            states: Arc::new([((Tool::Codex, [200; 32]), turn)].into()),
            titles: titles.then(|| Titles {
                owner: uuid::Uuid::new_v4().to_string().into(),
                claims: true,
                names: Arc::new([([200; 32], "Write the release notes".to_owned())].into()),
            }),
            details,
            projects,
        };
        let age = Duration::from_secs(600);
        Offer::new(
            "laptop",
            summary,
            now,
            age,
            Sessions::Ready(Box::new(source)),
        )
        .unwrap()
    }

    #[track_caller]
    fn until<T>(mut poll: impl FnMut() -> Option<T>) -> T {
        // Longer than one upload that got no answer and the wait before the next.
        let limit = Instant::now() + Duration::from_secs(40);
        loop {
            if let Some(value) = poll() {
                return value;
            }
            assert!(Instant::now() < limit, "the Hub took too long");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_device_shows_what_another_one_shares_and_only_that() {
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let empty = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: Vec::new(),
        };
        hub.publish_and_wait(&empty, Utc::now(), false);
        let mut laptop = Connection::start(hub.endpoint().unwrap(), || ()).unwrap();
        until(|| (laptop.state().status == Status::Connected).then_some(()));
        let reader = Reader::start(hub.endpoint().unwrap(), || ()).unwrap();
        let today = Local::now().date_naive();
        let mut version = 0;
        let mut read = |range| {
            version += 1;
            reader.ask(Request {
                devices: vec!["laptop".into()],
                range,
                day: today,
                version,
                attempt: 0,
            });
            let (_, works) = until(|| reader.reply());
            let works = works.unwrap();
            assert_eq!(works.len(), 1);
            works
        };
        let share = |choices| {
            let now = Utc::now();
            laptop.offer_usage(Some(offer(choices, now)));
            until(|| {
                let published = hub.dashboard_inventory()?;
                let devices = published.devices["devices"].as_array()?;
                let device = devices.iter().find(|row| row["deviceId"] == "laptop")?;
                let stamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
                let current = device["updatedAt"] == *stamp
                    && device["periods"]["today"]["sessions"].as_object()?.len() == 2
                    && laptop.upload_status() == UploadStatus::DailySessionsShared;
                current.then_some(())
            });
        };

        // What a phone reads, which doesn't ask for the pages.
        let live = |period: &str| {
            let stats = hub.dashboard_inventory().unwrap().stats.clone();
            assert!(stats.get("sessionDetailsOmitted").is_none(), "{stats}");
            let of_device = &stats["devices"][0]["periods"][period];
            let all = stats["periods"][period].clone();
            assert_eq!(all["sessions"], of_device["sessions"]);
            assert_eq!(all["projects"], of_device["projects"]);
            all
        };
        let month_days = u64::from(today.day());

        // Only the number of tokens of each session.
        share([false; 3]);
        let month = live("month");
        assert_eq!(
            month["sessions"].as_object().unwrap().len() as u64,
            1 + month_days
        );
        for row in month["sessions"].as_object().unwrap().values() {
            assert_eq!(row.as_object().unwrap().len(), 4, "{row}");
        }
        assert!(month["projects"].is_null());
        let works = read(ProjectRange::Yesterday);
        assert_eq!(works[0].sessions.len(), 2);
        let before = ["client", "sessionId", "totalTokens", "unpricedTokens"];
        for row in works[0].sessions.values() {
            let mut fields: Vec<_> = row.as_object().unwrap().keys().collect();
            fields.sort();
            assert_eq!(fields, before);
        }

        share([true, false, false]);
        let works = read(ProjectRange::Yesterday);
        assert!(!works[0].incomplete && works[0].projects.incomplete);
        assert!(works[0].projects.rows.is_empty());
        let text = format!("{:?}", works[0].sessions);
        assert!(
            !text.contains("Shop") && !text.contains("private"),
            "{text}"
        );
        let shown = DevicesWork::new(None, &works, ProjectRange::Yesterday, today);
        assert!(shown.partial);
        assert_eq!(shown.report.sessions.len(), 2);

        share([true, true, false]);
        for (period, days) in [("today", 1), ("month", month_days)] {
            let shown = live(period);
            let rows = shown["sessions"].as_object().unwrap();
            let (parent, main) = rows
                .iter()
                .find(|(_, row)| row["projectLabel"] == "Shop")
                .unwrap();
            assert_eq!(main["totalTokens"], 100 * days);
            assert_eq!(main["turnEnded"], false);
            assert_eq!(main["liveActivity"]["state"], "running");
            for row in rows.values().filter(|row| row["projectLabel"] == "docs") {
                assert!(row["lastUsedAt"].is_string() && row.get("turnEnded").is_none());
                let started_by = row["parentSessionId"].as_str().unwrap();
                assert_eq!(*parent, format!("codex:{started_by}"));
            }
            for project in ["shop", "docs"] {
                assert_eq!(shown["projects"][project]["tokens"], 100 * days, "{shown}");
            }
            assert!(!shown.to_string().contains("private"));
        }
        for (range, days) in [
            (ProjectRange::Today, 1),
            (ProjectRange::Yesterday, 1),
            (ProjectRange::Last7, 7),
            (ProjectRange::Last30, 30),
        ] {
            let works = read(range);
            let shown = DevicesWork::new(None, &works, range, today);
            assert!(!shown.partial, "{range:?}");
            let report = &shown.report;
            assert_eq!(report.sessions.len(), 1 + days, "{range:?}");
            assert_eq!(
                report.entries.len(),
                1,
                "one conversation started the others"
            );
            let entry = &report.entries[0];
            assert_eq!(report.tokens(entry), 200 * days as u64);
            let used = report.usage(entry);
            assert!((used.local_cost.usd - days as f64).abs() < 1e-9);
            assert_eq!(used.local_cost.unpriced, 40 * days as u64);
            let names: Vec<_> = (report.projects.rows.iter())
                .map(|row| (&*row.name, row.tokens.total(), row.session_count()))
                .collect();
            let each = 100 * days as u64;
            assert!(names.contains(&("Shop", each, 1)) && names.contains(&("docs", each, days)));
            let recap = crate::recap::sessions(report);
            assert_eq!(recap.len(), 1);
            assert!(recap[0].subagents && recap[0].minute.is_some());
            assert_eq!((&*recap[0].project, &*recap[0].title), ("Shop", ""));
        }

        // All time has the projects of all time and the sessions of the month.
        let works = read(ProjectRange::AllTime);
        assert_eq!(works[0].projects.rows["shop"].tokens, 600);
        let shown = DevicesWork::new(None, &works, ProjectRange::AllTime, today);
        assert!(shown.partial);

        // The next summary takes the names back.
        share([true, false, false]);
        let devices = hub.dashboard_inventory().unwrap().devices.to_string();
        assert!(!devices.contains("Shop") && !devices.contains("docs"));
        let works = read(ProjectRange::Last7);
        assert!(works[0].projects.rows.is_empty());
        assert!(!format!("{:?}", works[0].sessions).contains("Shop"));
    }

    /// As the original app sends it: details in the report and only a few of them known.
    #[tokio::test]
    async fn an_older_device_shows_the_sessions_in_its_report() {
        let now = Utc::now();
        let at = now.to_rfc3339();
        let device = json!({
            "deviceId": "old", "updatedAt": at,
            "periodWindows": {"today": {"key": now.date_naive(),
                "endsAt": (now + TimeDelta::hours(5)).to_rfc3339()}},
            "periods": {"today": {"totalTokens": 160, "sessions": {
                "claude:one": {"client": "claude", "sessionId": "one", "totalTokens": 100,
                    "costUsd": 0.25, "startedAt": at, "lastUsedAt": at, "title": "Private title",
                    "projectId": "C:/private/shop", "projectLabel": "SHOP",
                    "models": {"claude-opus-5": 100}},
                "claude:two": {"client": "claude", "sessionId": "two", "totalTokens": 40,
                    "startedAt": "", "lastUsedAt": "", "projectLabel": "",
                    "parentSessionId": "one"},
                "future:x": {"client": "future", "sessionId": "x", "totalTokens": 20},
            }}, "allTime": {"totalTokens": 500}},
        });
        let endpoint = Endpoint::new("http://127.0.0.1:9", SECRET).unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let source = Source {
            client: &client,
            endpoint: &endpoint,
            id: "old",
            device: &device,
        };
        let mut request = Request {
            devices: vec!["old".into()],
            range: ProjectRange::Today,
            day: now.date_naive(),
            version: 0,
            attempt: 0,
        };
        let work = source.read(&request, now).await;
        assert!(!work.incomplete && !work.projects.incomplete);
        assert_eq!(work.projects.rows["shop"].tokens, 100);
        assert!(format!("{:?}", work.sessions).contains("Private title"));
        let shown = DevicesWork::new(None, &[Arc::new(work)], request.range, request.day);
        // This app doesn't know the third tool.
        assert!(shown.partial);
        assert_eq!(shown.report.sessions.len(), 2);
        assert_eq!(shown.report.entries.len(), 1);
        let costs = shown.report.sessions.iter().map(|row| {
            let cost = &row.session.local_cost;
            (cost.usd, cost.unpriced)
        });
        assert_eq!(costs.collect::<Vec<_>>(), [(0.25, 0), (0.0, 40)]);

        // It has no pages for other dates, and says nothing about the projects.
        request.range = ProjectRange::Last7;
        assert!(source.read(&request, now).await.incomplete);
        request.range = ProjectRange::AllTime;
        assert!(source.read(&request, now).await.projects.incomplete);
    }
}
