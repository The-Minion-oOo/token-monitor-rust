//! What the recap tells about: the history of the devices chosen in the header of the Dashboard,
//! with the sessions and the subscriptions behind it.

use super::invite::Invite;
use crate::desktop_locale::{Language, Text};
use crate::hub::history::dashboard::DeviceHistories;
use crate::hub_client::work::DeviceWork;
use crate::projects::ProjectRange;
use crate::recap::{History, Notes, Report, Session, YearValue, shared_notes};
use crate::usage::DevicesWork;
use crate::windows::billing::Billing;
use crate::windows::currency;
use crate::windows::dashboard_window::DeviceState;
use chrono::{Datelike, NaiveDate};
use std::collections::BTreeMap;
use std::sync::Arc;

type Works = Arc<Vec<Arc<DeviceWork>>>;

/// The device of the year notes that this computer made.
pub(in crate::windows) const HERE: &str = "here";

/// Everything that changes the data.
#[derive(Clone)]
pub(super) struct Key {
    /// The device or the devices.
    pub scope: Vec<String>,
    pub today: NaiveDate,
    /// This computer has a translated name among the devices.
    pub language: Language,
    report: Arc<Report>,
    histories: Option<Arc<DeviceHistories>>,
    billing: Option<(u64, currency::BillingRates)>,
    works: Option<Works>,
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        let histories = |key: &Self| key.histories.as_ref().map(Arc::as_ptr);
        let works = |key: &Self| key.works.as_ref().map(Arc::as_ptr);
        self.scope == other.scope
            && self.today == other.today
            && self.language == other.language
            && Arc::ptr_eq(&self.report, &other.report)
            && histories(self) == histories(other)
            && works(self) == works(other)
            && self.billing == other.billing
    }
}

pub(in crate::windows) struct Data {
    pub(super) key: Key,
    /// The history of other devices, alone or with this one's.
    others: Option<History>,
    /// The sessions, unless this computer is the only device.
    sessions: Option<Vec<Session>>,
    /// Whether another device shares its sessions.
    pub(super) shared: bool,
    pub(super) notes: Notes,
    /// What the subscriptions returned in each year, when every device is chosen.
    pub(super) values: BTreeMap<i32, YearValue>,
}

impl Data {
    pub(super) fn history(&self) -> &History {
        self.others.as_ref().unwrap_or(&self.key.report.history)
    }

    pub(super) fn sessions(&self) -> &[Session] {
        self.sessions.as_ref().unwrap_or(&self.key.report.sessions)
    }
}

/// What the page draws, and in which currency.
#[derive(Clone)]
pub(in crate::windows) struct Frame {
    pub(super) data: Arc<Data>,
    pub(super) currency: currency::Display,
}

impl Frame {
    pub(in crate::windows) fn new(data: Arc<Data>, currency: currency::Display) -> Self {
        Self { data, currency }
    }
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data) && self.currency == other.currency
    }
}

/// Keeps the data of the page while it is open.
#[derive(Default)]
pub(in crate::windows) struct Desk(Option<Arc<Data>>);

impl Desk {
    /// Lets go of the data and returns whether there was any.
    pub(in crate::windows) fn clear(&mut self) -> bool {
        self.0.take().is_some()
    }

    /// The data, put together again only when something in it changed. The other devices are
    /// chosen in `scope`, and their histories come from the Hub. `billing` is there when no device
    /// is left out, because subscriptions aren't kept by device.
    pub(in crate::windows) fn gather(
        &mut self,
        report: &Arc<Report>,
        scope: Option<(&DeviceState, Arc<DeviceHistories>, Option<Works>)>,
        today: NaiveDate,
        language: Language,
        billing: Option<(&Billing, currency::BillingRates)>,
        invite: &Invite,
    ) -> Arc<Data> {
        let (scope, histories, works) = scope
            .map_or((None, None, None), |(scope, histories, works)| {
                (Some(scope), Some(histories), works)
            });
        let here = scope.is_none_or(DeviceState::local_usage);
        let peers: Vec<_> = scope.into_iter().flat_map(DeviceState::peers).collect();
        let key = Key {
            scope: (here.then_some(HERE).into_iter())
                .chain(peers.iter().map(|peer| &*peer.id))
                .map(str::to_owned)
                .collect(),
            today,
            language,
            report: Arc::clone(report),
            histories,
            works,
            billing: billing.map(|(billing, rates)| (billing.revision(), rates)),
        };
        if let Some(data) = self.0.as_ref().filter(|data| data.key == key) {
            return Arc::clone(data);
        }
        let mut devices: Vec<(&str, &History, Notes)> = Vec::new();
        if here {
            let name = language.text(Text::DashboardThisDevice);
            devices.push((name, &report.history, invite.notes(HERE)));
        }
        for peer in &peers {
            let histories = key.histories.as_ref();
            if let Some(history) = histories.and_then(|all| all.device(&peer.id)) {
                let notes = invite.notes(&scope.expect("a device").note_key(&peer.id));
                devices.push((&peer.name, &history.recap, notes));
            }
        }
        let notes: Vec<_> = devices
            .iter()
            .map(|(_, history, notes)| (*history, notes.clone()))
            .collect();
        let notes = shared_notes(&notes);
        let others = (!here || devices.len() > 1).then(|| match devices.as_slice() {
            [(_, history, _)] => (*history).clone(),
            devices => History::together(devices.iter().map(|&(name, history, _)| (name, history))),
        });
        let history = others.as_ref().unwrap_or(&report.history);
        let mut values = BTreeMap::new();
        if let Some((billing, rates)) = billing.filter(|(billing, _)| !billing.is_empty()) {
            for days in history.days.chunk_by(|a, b| a.date.year() == b.date.year()) {
                let year = days[0].date.year();
                if let Some(value) = billing.year_value(rates, year, today, days) {
                    values.insert(year, value);
                }
            }
        }
        // Another device tells which sessions it had this month, as far as it shares them.
        let works = key.works.as_ref().map_or(&[][..], |works| works);
        let shared = DevicesWork::new(None, works, ProjectRange::AllTime, today);
        let peers = crate::recap::sessions(&shared.report);
        let shared = !peers.is_empty();
        let sessions = scope.map(|_| {
            let own = here.then_some(&report.sessions).into_iter().flatten();
            own.cloned().chain(peers).collect()
        });
        let data = Arc::new(Data {
            shared,
            sessions,
            others,
            notes,
            values,
            key,
        });
        self.0 = Some(Arc::clone(&data));
        data
    }
}

#[cfg(test)]
impl Frame {
    /// The page's data for a history of this computer alone.
    pub(super) fn of(
        history: &serde_json::Value,
        sessions: Vec<Session>,
        today: NaiveDate,
    ) -> Self {
        let history = History::read(history);
        let report = Arc::new(Report { history, sessions });
        let folder = tempfile::tempdir().unwrap();
        let invite = Invite::open(folder.path());
        let data = Desk::default().gather(&report, None, today, Language::English, None, &invite);
        Self::new(data, currency::Display::usd())
    }
}

/// A year with two tools, three projects and a session every morning.
#[cfg(test)]
pub(super) fn year(scale: u64) -> Frame {
    use chrono::Days;
    use serde_json::json;
    let today = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
    let start = today - Days::new(200);
    let days: Vec<_> = (0..200)
        .map(|index| {
            let tokens = scale * (100_000 + index % 9 * 40_000);
            let (codex, claude) = (tokens / 4, tokens - tokens / 4);
            json!({"date": start + Days::new(index), "tokens": tokens, "cost": 1.5,
                "cacheReadTokens": tokens / 2, "outputTokens": tokens / 10,
                "activeTimeMs": 3_600_000,
                "perClient": {"codex": {"tokens": codex, "cost": 0.5},
                    "claude": {"tokens": claude, "cost": 1.0}},
                "perModel": {"gpt-6": {"tokens": codex, "cost": 0.5},
                    "claude-opus-5": {"tokens": claude, "cost": 1.0}}})
        })
        .collect();
    let sessions = (0..200).map(|index| Session {
        automated: false,
        title: format!("Task {index}"),
        tokens: (scale * 90_000) as f64,
        cost: 0.9,
        day: start + Days::new(index),
        minute: Some(9 * 60 + index as u32 % 120),
        tool: "codex".into(),
        project: ["alpha-api", "billing-web", "docs-site"][index as usize % 3].into(),
        subagents: index % 4 == 0,
    });
    let history =
        json!({"daily": days, "dailyTotals": days, "summary": {"activeDaysComplete": true}});
    Frame::of(&history, sessions.collect(), today)
}

/// The same year on this computer and on a laptop.
#[cfg(test)]
pub(super) fn on_two_devices(language: Language) -> Frame {
    let mut frame = year(1);
    let data = Arc::get_mut(&mut frame.data).unwrap();
    let history = &data.key.report.history;
    let name = language.text(Text::DashboardThisDevice);
    let devices = [(name, history), ("Laptop", history)];
    data.others = Some(History::together(devices.into_iter()));
    data.key.language = language;
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::DeviceSummary;
    use crate::windows::dashboard_window::{DeviceFeed, DeviceSource};
    use serde_json::{Value, json};

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn history(from: &str, tokens: &[u64], longest: u64) -> Value {
        let days = tokens.iter().zip(day(from).iter_days());
        let days: Vec<_> = days
            .map(|(tokens, date)| {
                json!({"date": date, "tokens": tokens, "cost": 1,
                    "perClient": {"codex": {"tokens": tokens, "cost": 1}}})
            })
            .collect();
        json!({"daily": days, "dailyTotals": days, "summary": {"activeDaysComplete": true,
            "timeMetrics": {"longestContinuousMs": longest, "maxConcurrentSessions": 2}}})
    }

    fn session() -> Session {
        Session {
            automated: false,
            title: "Task".into(),
            tokens: 5.0,
            cost: 1.0,
            day: day("2026-12-01"),
            minute: None,
            tool: "codex".into(),
            project: "alpha-api".into(),
            subagents: false,
        }
    }

    #[test]
    fn the_page_tells_about_the_devices_that_are_chosen() {
        let wire = json!([
            {"deviceId": "here", "hostname": "This one"},
            {"deviceId": "laptop", "hostname": "Laptop", "historyAvailable": true,
                "history": history("2026-12-02", &[30, 30, 0], 900)},
            {"deviceId": "old", "hostname": "Old", "historyAvailable": true,
                "history": history("2025-12-30", &[7, 7, 7], 800)},
        ]);
        let histories = DeviceHistories::read(&json!({"devices": wire})).unwrap();
        let histories = Arc::new(histories);
        let mut state = DeviceState::default();
        state.sync(Some(DeviceFeed {
            source: DeviceSource::Hosted,
            local_id: Some("here".into()),
            devices: DeviceSummary::read(&wire, chrono::Utc::now()).into(),
            published_at: None,
            ready: true,
        }));
        let folder = tempfile::tempdir().unwrap();
        let mut invite = Invite::open(folder.path());
        invite.note_devices(&state, &histories);
        // A device that was used in two years has no note, because its records may be older.
        assert_eq!(invite.notes("host:laptop")[&2026].longest_ms, 900.0);
        assert!(invite.notes("host:old").is_empty());

        let report = Arc::new(Report {
            history: History::read(&history("2026-12-01", &[10, 10], 700)),
            sessions: vec![session()],
        });
        let today = day("2026-12-20");
        let mut desk = Desk::default();
        let mut gather_in = |state: &DeviceState, language| {
            let scope = Some((state, Arc::clone(&histories), None));
            desk.gather(&report, scope, today, language, None, &invite)
        };
        let named = gather_in(&state, Language::Spanish);
        assert_eq!(named.key.language, Language::Spanish);
        assert!(!Arc::ptr_eq(&named, &gather_in(&state, Language::English)));
        let mut gather = |state: &DeviceState| gather_in(state, Language::English);
        let tokens =
            |data: &Data| -> f64 { data.history().days.iter().map(|day| day.tokens).sum() };
        let all = gather(&state);
        assert_eq!((tokens(&all), all.sessions().len()), (101.0, 1));
        assert_eq!(all.key.scope, ["here", "laptop", "old"]);
        // Nothing is put together twice.
        assert!(Arc::ptr_eq(&all, &gather(&state)));
        assert!(state.select(1));
        let own = gather(&state);
        assert_eq!((tokens(&own), own.sessions().len()), (20.0, 1));
        assert!(own.others.is_none());
        // Another device is told about without this computer's sessions.
        assert!(state.select(2));
        let laptop = gather(&state);
        assert_eq!((tokens(&laptop), laptop.sessions().len()), (60.0, 0));
        assert_eq!(laptop.notes[&2026].longest_ms, 900.0);
    }

    #[test]
    fn active_days_on_a_hub_count_for_the_invitation() {
        let wire = json!([{"deviceId": "laptop", "hostname": "Laptop", "historyAvailable": true,
            "history": history("2026-12-02", &[30, 30, 0, 30], 0)}]);
        let histories = DeviceHistories::read(&json!({"devices": wire})).unwrap();
        let histories = Arc::new(histories);
        let folder = tempfile::tempdir().unwrap();
        let mut invite = Invite::open(folder.path());
        let own: Vec<_> = day("2026-11-30").iter_days().take(5).collect();
        let today = day("2026-12-20");
        invite.consider(today, Some(&own));
        assert_eq!(invite.offered(), None);
        // Three more days, of which two were active here too.
        invite.note_devices(&DeviceState::default(), &histories);
        invite.consider(today, Some(&own));
        assert_eq!(invite.offered(), None);
        invite.consider(today, Some(&[&own[..], &[day("2026-12-08")]].concat()));
        assert_eq!(invite.offered(), Some(2026));
        // The notes outlast a restart.
        let again = Invite::open(folder.path());
        assert_eq!(again.notes("host:laptop"), invite.notes("host:laptop"));
        assert!(again.notes("host:laptop").contains_key(&2026));
    }
}
