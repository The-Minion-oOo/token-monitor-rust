//! What every device on the Hub used, for the views and the readouts that show one total.
//!
//! This computer always counts with its own reading, so nothing waits for the Hub and nothing
//! counts twice. The others count with what they reported last, also while the Hub is away, until
//! the day or the month of that report ends.

use super::dashboard_window::{DeviceFeed, DeviceSource};
use super::hub_receiver::{AGE_REFRESH, Receiver};
use super::{ChartDay, Period, RangeUsage, TrayApp};
use crate::desktop_locale::Language;
use crate::hub::history::dashboard::{DeviceHistories, DeviceHistory};
use crate::hub::{AggregatePeriod, DeviceAccounting, DeviceReport, DeviceSummary};
use crate::hub_client::Status;
use crate::scanner_report::ByTool;
use crate::usage::{ActivityDayPrice, ModelReport, empty_tool_counts};
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use eframe::egui::{Context, ViewportId};
use serde::Serialize;
use serde_json::Value;
use std::cell::{Cell, OnceCell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the days of the other devices are read again. Their today comes with every update.
const DAYS_REFRESH: Duration = Duration::from_secs(5 * 60);

/// What the others used in a period, and how many of them didn't say.
#[derive(Default)]
struct Others {
    usage: DeviceReport,
    /// The tokens whose kind it didn't say.
    unclassified: u64,
    missing: usize,
}

/// What a total of several devices has beside its tools.
#[derive(Clone, Copy)]
pub(super) struct Shared {
    /// The ones that didn't report this range.
    pub(super) missing: usize,
    /// The tokens of tools that this version doesn't know.
    pub(super) rest: u64,
}

struct Day {
    tools: ByTool<u64>,
    other_tokens: u128,
    usd: f64,
    unpriced: u128,
}

impl Default for Day {
    fn default() -> Self {
        Self {
            tools: empty_tool_counts(),
            other_tokens: 0,
            usd: 0.0,
            unpriced: 0,
        }
    }
}

impl Day {
    fn add(&mut self, usage: &DeviceAccounting) {
        let empty = empty_tool_counts();
        let tools = usage.clients.as_deref().unwrap_or(&empty);
        let known: u128 = tools.iter().copied().map(u128::from).sum();
        add(&mut self.tools, tools);
        self.other_tokens += u128::from(usage.tokens).saturating_sub(known);
        self.usd += usage.usd();
        self.unpriced += u128::from(
            usage
                .unpriced_tokens
                .unwrap_or(usage.tokens)
                .min(usage.tokens),
        );
    }

    fn apply(&self, day: &mut ChartDay) {
        add(
            day.tokens.get_or_insert_with(empty_tool_counts),
            &self.tools,
        );
        day.other_tokens += self.other_tokens;
    }
}

fn observed_day(peer: &DeviceSummary) -> Option<NaiveDate> {
    peer.observation_day
        .or_else(|| peer.observed_at.map(|at| at.date_naive()))
}

#[derive(Default)]
pub(super) struct AllDevices {
    feed: Option<DeviceFeed>,
    history: Option<Arc<DeviceHistories>>,
    /// The usage of this computer that the sums were made with.
    usage: (u64, NaiveDate),
    now: DateTime<Utc>,
    /// When a report ends that counts now.
    until: Option<DateTime<Utc>>,
    others: [OnceCell<Others>; Period::HOME.len()],
    sums: [OnceCell<ModelReport>; Period::HOME.len()],
    days: OnceCell<BTreeMap<NaiveDate, Day>>,
    prices: OnceCell<BTreeMap<NaiveDate, ActivityDayPrice>>,
    /// Something on screen or in a readout needs the days of the others.
    asked: Cell<bool>,
    /// Wakes the app to read them.
    ctx: Option<Context>,
    read_at: Option<Instant>,
    /// The days are on their way from another Hub.
    reading: bool,
    /// Whether this computer uses a Hub, also while nothing is known of it.
    hub: bool,
}

/// What a file says about the devices whose usage is in it. It names none of them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Origin {
    devices: usize,
    /// When the others were known last, while the Hub is away.
    #[serde(skip_serializing_if = "Option::is_none")]
    others_as_of: Option<DateTime<Utc>>,
}

fn add(sum: &mut ByTool<u64>, more: &ByTool<u64>) {
    for (count, more) in sum.iter_mut().zip(more) {
        *count = count.saturating_add(*more);
    }
}

fn index(period: Period) -> usize {
    let place = Period::HOME.iter().position(|other| *other == period);
    place.unwrap_or_default()
}

impl AllDevices {
    /// Takes over what is new. Returns whether a total can be another one now.
    fn sync(
        &mut self,
        feed: Option<DeviceFeed>,
        history: Option<Arc<DeviceHistories>>,
        usage: (u64, NaiveDate),
        now: DateTime<Utc>,
    ) -> bool {
        let identity = |feed: &Option<DeviceFeed>| {
            feed.as_ref()
                .map(|feed| (feed.source, feed.local_id.clone()))
        };
        let new_identity = identity(&self.feed) != identity(&feed);
        if new_identity {
            self.history = None;
            self.read_at = None;
        }
        let devices =
            |feed: &Option<DeviceFeed>| feed.as_ref().map(|feed| Arc::clone(&feed.devices));
        let new_devices = match (devices(&self.feed), devices(&feed)) {
            (Some(held), Some(next)) => !Arc::ptr_eq(&held, &next) && held != next,
            (held, next) => held.is_some() != next.is_some(),
        };
        let new_days = history.is_some_and(|history| {
            let held = self.history.as_ref();
            let new = held.is_none_or(|held| !Arc::ptr_eq(held, &history));
            self.history = Some(history);
            new
        });
        let ended = self.until.is_some_and(|until| now >= until) || now < self.now;
        let ready = |feed: &Option<DeviceFeed>| feed.as_ref().is_some_and(|feed| feed.ready);
        let unknown = |feed: &DeviceFeed| {
            let held = self.history.as_ref();
            held.is_some_and(|history| !history.matches(&feed.devices))
        };
        if ended || new_devices && feed.as_ref().is_some_and(unknown) {
            self.read_at = None;
        }
        let changed = new_identity
            || new_devices
            || new_days
            || ended
            || self.usage.1 != usage.1
            || ready(&self.feed) != ready(&feed);
        self.feed = feed;
        if changed {
            self.others = Default::default();
            self.days = OnceCell::new();
            self.now = now;
            self.until = self.next_end(now);
        }
        if changed || self.usage != usage {
            self.sums = Default::default();
            self.prices = OnceCell::new();
            self.usage = usage;
        }
        changed
    }

    fn next_end(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let peers = self.feed.iter().flat_map(DeviceFeed::peers);
        peers
            .flat_map(|peer| {
                let day = (self.history.as_ref())
                    .and_then(|history| history.device(&peer.id)?.next_day_change(now));
                [peer.next_accounting_expiry(now), day]
            })
            .flatten()
            .min()
    }

    /// Whether another device counts.
    pub(super) fn any(&self) -> bool {
        self.count() > 1
    }

    /// The devices of the total, with this computer.
    pub(super) fn count(&self) -> usize {
        1 + self.feed.iter().flat_map(DeviceFeed::peers).count()
    }

    pub(super) fn feed(&self) -> Option<&DeviceFeed> {
        self.feed.as_ref()
    }

    /// What another device is called and what it is.
    pub(super) fn name(&self, id: &str) -> Option<(String, crate::device_kind::Kind)> {
        let mut peers = self.feed.iter().flat_map(DeviceFeed::peers);
        let peer = peers.find(|peer| peer.id == id)?;
        Some((peer.name.clone(), peer.kind))
    }

    /// Whether this computer uses a Hub.
    pub(super) fn hub(&self) -> bool {
        self.hub
    }

    /// Whether every other device said what it used in these periods.
    pub(super) fn complete(&self, periods: &[Period]) -> bool {
        let known = |period: &Period| self.others(*period).missing == 0;
        (self.feed.is_some() || !self.hub) && periods.iter().all(known)
    }

    pub(super) fn origin(&self) -> Origin {
        Origin {
            devices: self.count(),
            others_as_of: self.away(),
        }
    }

    /// Adds what the others used to the periods and the history of a file with every range.
    /// Returns whether all of it is known.
    pub(super) fn add_to_file(&self, periods: &mut Value, history: &mut Value) -> bool {
        let Some(feed) = &self.feed else {
            return !self.hub;
        };
        let day = self.usage.1;
        for period in [Period::Today, Period::Month, Period::AllTime] {
            let others = self.others(period);
            if others.missing > 0 {
                return false;
            }
            let period = &mut periods[period.hub_key()];
            crate::hub_wire::add_device(period, day, &others.usage);
            if others.unclassified > 0 {
                let known = period["unclassifiedTokens"].as_u64().unwrap_or(0);
                period["unclassifiedTokens"] = known.saturating_add(others.unclassified).into();
                period["capabilities"]["tokenComponents"] = false.into();
            }
        }
        let mut histories = vec![history.take()];
        let mut through = day;
        for peer in feed.peers() {
            let rows = self
                .days_of(&peer.id)
                .and_then(|history| history.export_rows(peer, self.now));
            match rows {
                Some((day, rows)) => {
                    through = through.max(day);
                    histories.push(rows);
                }
                None if peer.unused() => (),
                None => return false,
            }
        }
        *history = crate::hub::history::merge(&histories, through);
        true
    }

    /// The days of every device, as far as they are known.
    pub(super) fn history(&self) -> Option<&Arc<DeviceHistories>> {
        self.ask();
        self.history.as_ref()
    }

    /// Whether another Hub is asked for the days.
    pub(super) fn reading(&self) -> bool {
        self.reading
    }

    /// Since when the Hub is away, while its last numbers still count.
    pub(super) fn away(&self) -> Option<DateTime<Utc>> {
        let feed = self.feed.as_ref().filter(|feed| !feed.ready)?;
        self.any().then_some(feed.published_at).flatten()
    }

    /// Whether a device is missing from the total of `period`, or the Hub is away.
    pub(super) fn is_partial(&self, period: Option<Period>) -> bool {
        self.feed.as_ref().is_some_and(|feed| !feed.ready)
            || period.is_some_and(|period| self.others(period).missing > 0)
    }

    fn days_of(&self, id: &str) -> Option<&DeviceHistory> {
        self.history()?.device(id)
    }

    fn others(&self, period: Period) -> &Others {
        if period.derived().is_some() {
            self.ask();
        }
        self.others[index(period)].get_or_init(|| {
            let mut others = Others::default();
            let Some(feed) = &self.feed else {
                return others;
            };
            let key = period.hub_key();
            for peer in feed.peers() {
                let usage = match period.derived() {
                    Some(range) => self
                        .days_of(&peer.id)
                        .and_then(|days| days.report(peer, range, self.now)),
                    None => match peer.aggregate_period(key, feed.published_at, self.now) {
                        AggregatePeriod::Current(_) => peer.report(key).cloned(),
                        // Its day or month is over, and it didn't report the next one.
                        _ => None,
                    },
                };
                match usage {
                    Some(usage) => {
                        others.usage.add(&usage);
                        let known = peer
                            .raw_accounting(key)
                            .filter(|_| period.derived().is_none());
                        let unknown = known.map_or(0, DeviceAccounting::unknown_components);
                        others.unclassified = others.unclassified.saturating_add(unknown);
                    }
                    None => others.missing += 1,
                }
            }
            others
        })
    }

    /// The usage of this computer in a period with that of the others.
    pub(super) fn add<'a>(&'a self, period: Period, own: RangeUsage<'a>) -> RangeUsage<'a> {
        let Some(mut totals) = own.totals.filter(|_| self.any()) else {
            return own;
        };
        let others = self.others(period);
        for (tool, usage) in &others.usage.tools {
            totals[tool.index()] += u128::from(usage.tokens.total());
        }
        let pricing = own.pricing.map(|own| {
            self.sums[index(period)].get_or_init(|| {
                let mut usage = others.usage.clone();
                usage.add_own(own);
                usage.into_model_report(own.day)
            })
        });
        RangeUsage {
            totals: Some(totals),
            pricing,
            shared: Some(Shared {
                missing: others.missing,
                rest: others.usage.unsorted.rest.tokens.total(),
            }),
        }
    }

    /// Adds the days of the others to those of this computer. Each day is the date that the
    /// device had.
    pub(super) fn add_days(&self, days: &mut [ChartDay]) {
        if !self.any() {
            return;
        }
        let others = self.days();
        for day in days {
            if let Some(more) = others.get(&day.date) {
                more.apply(day);
            }
        }
    }

    /// Uses the same producer ranges in the dated rows and the headline of a file.
    pub(super) fn add_export_days(&self, period: Period, days: &mut Vec<ChartDay>) -> Option<()> {
        if period == Period::AllTime || !self.any() {
            return Some(());
        }
        let mut result: BTreeMap<_, _> = std::mem::take(days)
            .into_iter()
            .map(|day| (day.date, day))
            .collect();
        let feed = self.feed.as_ref()?;
        for peer in feed.peers() {
            for (date, usage) in self.peer_export_days(period, peer)? {
                let mut more = Day::default();
                more.add(usage);
                more.apply(result.entry(date).or_insert_with(|| ChartDay {
                    date,
                    tokens: None,
                    other_tokens: 0,
                }));
            }
        }
        days.extend(result.into_values());
        Some(())
    }

    fn peer_export_days<'a>(
        &'a self,
        period: Period,
        peer: &'a DeviceSummary,
    ) -> Option<BTreeMap<NaiveDate, &'a DeviceAccounting>> {
        if let Some(range) = period.derived() {
            return self.days_of(&peer.id)?.derived(peer, range, self.now);
        }
        let native = peer.accounting(period.hub_key(), self.now)?;
        if native.tokens == 0 {
            return Some(BTreeMap::new());
        }
        let day = observed_day(peer)?;
        if period == Period::Today {
            return Some(BTreeMap::from([(day, native)]));
        }
        let first = day.with_day(1)?;
        let mut selected: BTreeMap<_, _> = self
            .days_of(&peer.id)
            .into_iter()
            .flat_map(DeviceHistory::accounting_days)
            .filter(|(date, _)| (first..=day).contains(date))
            .collect();
        if let Some(live) = peer.accounting("today", self.now) {
            selected.insert(day, live);
        }
        let sum = selected
            .values()
            .map(|row| u128::from(row.tokens))
            .sum::<u128>();
        (sum == u128::from(native.tokens)).then_some(selected)
    }

    /// The dates on which another device was used.
    pub(super) fn dates(&self) -> impl Iterator<Item = NaiveDate> {
        let days = self.any().then(|| self.days());
        let days = days.into_iter().flatten();
        days.filter(|(_, usage)| {
            usage.other_tokens > 0 || usage.tools.iter().any(|count| *count > 0)
        })
        .map(|(day, _)| *day)
    }

    /// The costs of each day with those of the others.
    pub(super) fn prices<'a>(
        &'a self,
        own: Option<&'a BTreeMap<NaiveDate, ActivityDayPrice>>,
    ) -> Option<&'a BTreeMap<NaiveDate, ActivityDayPrice>> {
        let own = own?;
        if !self.any() {
            return Some(own);
        }
        let days = self.days();
        Some(self.prices.get_or_init(|| {
            let mut prices = own.clone();
            for (day, usage) in days {
                let price = prices.entry(*day).or_insert(ActivityDayPrice {
                    tokens: empty_tool_counts(),
                    usd: 0.0,
                    unpriced: 0,
                });
                add(&mut price.tokens, &usage.tools);
                price.usd += usage.usd;
                price.unpriced += usage.unpriced;
            }
            prices
        }))
    }

    fn days(&self) -> &BTreeMap<NaiveDate, Day> {
        self.ask();
        self.days.get_or_init(|| self.other_days())
    }

    fn other_days(&self) -> BTreeMap<NaiveDate, Day> {
        let mut days = BTreeMap::<_, Day>::new();
        for peer in self.feed.iter().flat_map(DeviceFeed::peers) {
            let mut own: BTreeMap<_, _> = (self.days_of(&peer.id).into_iter())
                .flat_map(DeviceHistory::accounting_days)
                .collect();
            let reported = observed_day(peer);
            if let Some((day, usage)) = reported.zip(peer.raw_accounting("today")) {
                let known = own.entry(day).or_insert(usage);
                if usage.tokens >= known.tokens {
                    *known = usage;
                }
            }
            for (day, usage) in own {
                days.entry(day).or_default().add(usage);
            }
        }
        days
    }

    /// Whether to ask the Hub for the days of the others.
    fn wants_days(&self) -> bool {
        let old = self.read_at.is_none_or(|at| at.elapsed() >= DAYS_REFRESH);
        self.any() && self.asked.get() && old
    }

    fn ask(&self) {
        if !self.asked.replace(true)
            && self.history.is_none()
            && let Some(ctx) = self.ctx.as_ref().filter(|_| self.any())
        {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}

impl TrayApp {
    /// Reads what the other devices reported, before anything shows a total.
    pub(super) fn sync_all_devices(&mut self, ctx: &Context) {
        let hosted = self.hub.as_ref().map(|hub| hub.address);
        let feed = match (self.hub_receiver.dashboard_devices(hosted), &self.hub) {
            (None, Some(hub)) => Some(self.dashboard_window.hub_devices(ctx, hub)),
            (feed, _) => feed,
        };
        let wanted = self.all_devices.wants_days();
        let external = |feed: &DeviceFeed| matches!(feed.source, DeviceSource::Connected(_));
        let download = self.hub_receiver.downloads_history();
        self.all_devices.reading = wanted && download && feed.as_ref().is_some_and(external);
        let days = match &feed {
            Some(feed) if wanted => match feed.source {
                DeviceSource::Hosted => self.dashboard_window.dashboard_hosted_history(),
                DeviceSource::Connected(_) if download => {
                    self.hub_receiver.dashboard_history(true, ctx)
                }
                DeviceSource::Connected(_) => self.hub_receiver.cached_dashboard_history(),
            },
            _ => None,
        };
        let days = days.filter(|days| {
            let devices = feed.as_ref().map(|feed| &feed.devices);
            devices.is_some_and(|devices| days.matches(devices))
        });
        if days.is_some() {
            self.all_devices.read_at = Some(Instant::now());
            self.all_devices.asked.set(false);
        }
        self.all_devices.ctx.get_or_insert_with(|| ctx.clone());
        self.all_devices.hub = self.hub.is_some() || self.hub_receiver.in_use();
        let usage = (self.usage_revision, Local::now().date_naive());
        if self.all_devices.sync(feed, days, usage, Utc::now()) {
            self.home_billing = None;
            self.invalidate_surfaces();
            ctx.request_repaint();
        }
        if let Some(until) = self.all_devices.until
            && let Ok(wait) = (until - Utc::now()).to_std()
        {
            ctx.request_repaint_after(wait);
        }
    }
}

/// What to say when the total can lack usage of the others.
pub(super) fn note(
    all: &AllDevices,
    receiver: &Receiver,
    hosting: bool,
    language: Language,
    ctx: &Context,
) -> Option<String> {
    if let Some(at) = all.away() {
        ctx.request_repaint_after(AGE_REFRESH);
        let age = language.age(at, Utc::now());
        return Some(language.fill(
            "The Hub isn’t connected. The other devices count as they were {age}.",
            &[("age", &age)],
        ));
    }
    let lost = matches!(
        receiver.state().status,
        Status::Reconnecting | Status::Unauthorized
    );
    (lost && !hosting && !all.any()).then(|| {
        let text = "The Hub isn’t connected, so only this computer counts.";
        language.phrase(text).to_owned()
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::hub::DeviceSummary;
    use crate::usage::{ModelUsage, Tokens, Tool};
    use serde_json::json;

    fn time(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn date(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn feed(devices: &Value, now: DateTime<Utc>) -> DeviceFeed {
        DeviceFeed {
            source: DeviceSource::Hosted,
            local_id: Some("own".into()),
            devices: DeviceSummary::read(devices, now).into(),
            published_at: Some(now),
            ready: true,
        }
    }

    /// The devices on a Hub at noon of `day`. "own" is this computer.
    pub(in crate::windows) fn of(devices: &Value, day: NaiveDate) -> AllDevices {
        let now = day.and_hms_opt(12, 0, 0).unwrap().and_utc();
        let mut all = AllDevices {
            hub: true,
            ..AllDevices::default()
        };
        let history = DeviceHistories::read(&json!({ "devices": devices })).unwrap();
        all.sync(
            Some(feed(devices, now)),
            Some(history.into()),
            (1, day),
            now,
        );
        all
    }

    /// Another device that used Claude Code on `day` and the day before, and a tool that this
    /// version doesn't know.
    pub(in crate::windows) fn laptop(day: NaiveDate) -> Value {
        let period = |claude: u64| {
            json!({
                "totalTokens": claude + 10, "costUsd": 0.2, "unpricedTokens": 10,
                "clients": {"claude": claude, "newtool": 10}, "clientCosts": {"claude": 0.2},
                "clientUnpricedTokens": {"newtool": 10},
                "models": {"claude-test": claude},
                "clientModels": {"claude": {"claude-test": claude}},
                "clientModelCosts": {"claude": {"claude-test": 0.2}},
            })
        };
        let row = |tokens: u64| json!({"tokens": tokens, "cost": 0.1, "outputTokens": 5});
        let before = day.pred_opt().unwrap();
        let next = day.succ_opt().unwrap();
        let month = (day + chrono::Months::new(1))
            .format("%Y-%m-01")
            .to_string();
        json!({
            "deviceId": "laptop", "hostname": "Travel laptop", "updatedAt": format!("{day}T11:00:00Z"),
            "periodWindows": {
                "timeZone": "Etc/UTC",
                "today": {"key": day, "endsAt": format!("{next}T00:00:00Z")},
                "month": {"endsAt": format!("{month}T00:00:00Z")},
            },
            "periods": {"today": period(40), "month": period(70), "allTime": period(490)},
            "historyAvailable": true,
            "history": {"daily": [{
                "date": before, "tokens": 30, "cost": 0.1, "outputTokens": 5,
                "perClient": {"claude": row(30)}, "perModel": {"claude-test": row(30)},
            }]},
        })
    }

    fn own(day: NaiveDate, tokens: u64) -> ModelReport {
        let usage = ModelUsage {
            tokens: Tokens {
                input: tokens,
                ..Tokens::default()
            },
            cost_usd: 1.0,
            unpriced_tokens: 0,
        };
        ModelReport {
            day,
            tools: [(Tool::Codex, usage)].into(),
            models: [(Tool::Codex, [("gpt-test".to_owned(), usage)].into())].into(),
            timing: None,
            unsorted: Default::default(),
        }
    }

    fn range(report: &ModelReport) -> RangeUsage<'_> {
        RangeUsage {
            totals: Some(report.tool_totals()),
            pricing: Some(report),
            shared: None,
        }
    }

    #[test]
    fn every_device_counts_once_with_its_last_reading() {
        let day = date("2026-12-20");
        let own = own(day, 100);
        // What the Hub has of this computer is older than its own reading.
        let here = json!({"deviceId": "own", "updatedAt": "2026-12-20T09:00:00Z",
            "periods": {"today": {"totalTokens": 60, "clients": {"codex": 60}}}});
        let devices = json!([here, laptop(day)]);
        let mut all = of(&devices, day);
        let total = |all: &AllDevices, period| {
            let usage = all.add(period, range(&own));
            let (usd, unpriced) = usage.pricing.unwrap().pricing_totals();
            let missing = usage.shared.map(|shared| shared.missing);
            (usage.tokens(), (usd * 10.0).round(), unpriced, missing)
        };
        assert_eq!(all.count(), 2);
        assert_eq!(total(&all, Period::Today), (Some(150), 12.0, 10, Some(0)));
        assert_eq!(total(&all, Period::AllTime), (Some(600), 12.0, 10, Some(0)));
        // The day before comes from the history.
        assert_eq!(
            total(&all, Period::Yesterday),
            (Some(130), 11.0, 0, Some(0))
        );
        let today = all.add(Period::Today, range(&own));
        assert_eq!(today.totals.unwrap()[Tool::Claude.index()], 40);
        let models = &today.pricing.unwrap().models;
        assert_eq!(models[&Tool::Claude]["claude-test"].tokens.total(), 40);
        assert_eq!(models[&Tool::Codex]["gpt-test"].tokens.total(), 100);

        // Without the Hub, the last reading counts until its day ends.
        let away = |all: &mut AllDevices, now| {
            let feed = DeviceFeed {
                ready: false,
                published_at: Some(time("2026-12-20T12:00:00Z")),
                ..feed(&devices, now)
            };
            all.sync(Some(feed), None, (1, day), now)
        };
        assert!(away(&mut all, time("2026-12-20T20:00:00Z")));
        assert_eq!(total(&all, Period::Today), (Some(150), 12.0, 10, Some(0)));
        assert_eq!(all.away(), Some(time("2026-12-20T12:00:00Z")));
        assert!(!away(&mut all, time("2026-12-20T23:59:00Z")));
        assert!(away(&mut all, time("2026-12-21T00:00:00Z")));
        assert_eq!(total(&all, Period::Today), (Some(100), 10.0, 0, Some(1)));
        assert_eq!(total(&all, Period::AllTime), (Some(600), 12.0, 10, Some(0)));

        // New usage here changes the sum at once.
        all.sync(
            all.feed.clone(),
            None,
            (2, day),
            time("2026-12-21T00:01:00Z"),
        );
        let more = super::tests::own(day, 200);
        assert_eq!(all.add(Period::AllTime, range(&more)).tokens(), Some(700));
        let priced = all.add(Period::AllTime, range(&more)).pricing.unwrap();
        assert_eq!(priced.total_tokens(), 700);

        // Without another device, nothing changes.
        let alone = of(&json!([here]), day);
        let usage = alone.add(Period::Today, range(&own));
        assert!(usage.shared.is_none() && usage.tokens() == Some(100));
    }

    #[test]
    fn changing_hubs_or_the_local_id_expires_the_previous_scope() {
        let day = date("2026-12-20");
        let now = time("2026-12-20T12:00:00Z");
        let mut here = laptop(day);
        here["deviceId"] = "own".into();
        here["periods"]["today"]["totalTokens"] = 75.into();
        let devices = json!([here, laptop(day)]);
        let mut all = of(&devices, day);
        let own = own(day, 100);
        assert_eq!(all.add(Period::Today, range(&own)).tokens(), Some(150));
        assert!(all.complete(&[Period::Yesterday]));
        let mut next = feed(&devices, now);
        next.source = DeviceSource::Connected(uuid::Uuid::nil());
        assert!(all.sync(Some(next.clone()), None, (1, day), now));
        assert!(!all.complete(&[Period::Yesterday]));
        assert_eq!(all.add(Period::Today, range(&own)).tokens(), Some(150));
        next.local_id = Some("laptop".into());
        assert!(all.sync(Some(next), None, (1, day), now));
        assert_eq!(all.add(Period::Today, range(&own)).tokens(), Some(175));
    }

    #[test]
    fn repeated_ids_count_once_and_separate_ids_with_one_name_count_twice() {
        let day = date("2026-12-20");
        let now = time("2026-12-20T12:00:00Z");
        let mut alias = laptop(day);
        alias["deviceId"] = "same-machine-new-id".into();
        let devices = json!([laptop(day), laptop(day), alias]);
        let mut all = AllDevices::default();
        all.sync(Some(feed(&devices, now)), None, (1, day), now);
        let own = own(day, 100);
        assert_eq!(all.count(), 3);
        assert_eq!(all.add(Period::Today, range(&own)).tokens(), Some(200));
    }

    #[test]
    fn the_average_rate_uses_only_timed_tokens_and_their_durations() {
        let day = date("2026-12-20");
        let mut timed = laptop(day);
        timed["periods"] = json!({
            "today": {"totalTokens": 50, "outputTokens": 20, "costUsd": 0.125,
                "clients": {"codex": 50}, "timedTokens": 40, "timedOutputTokens": 20,
                "timedDurationMs": 2000},
            "month": {"totalTokens": 250}, "allTime": {"totalTokens": 500},
        });
        let mut untimed = timed.clone();
        untimed["deviceId"] = "untimed".into();
        untimed["periods"] = json!({
            "today": {"totalTokens": 25, "outputTokens": 5, "costUsd": 0.125},
            "month": {"totalTokens": 50}, "allTime": {"totalTokens": 100},
        });
        let all = of(&json!([timed, untimed]), day);
        let mut own = own(day, 100);
        own.tools.get_mut(&Tool::Codex).unwrap().cost_usd = 0.25;
        own.timing = Some(Default::default());
        own.timing.as_mut().unwrap().all = crate::live_rate::Counters {
            timed_tokens: 60,
            timed_output_tokens: 30,
            total_duration_ms: 1000,
        };
        let usage = all.add(Period::Today, range(&own));
        let price = usage.pricing.unwrap();
        let timing = price.timing.as_ref().unwrap().all;
        assert_eq!(timing.timed_tokens, 100);
        assert_eq!(timing.timed_output_tokens, 50);
        assert_eq!(timing.total_duration_ms, 3000);
        assert_eq!(price.pricing_totals(), (0.5, 0));
        assert_eq!(usage.tokens(), Some(175));
    }

    #[test]
    fn a_peer_can_report_the_full_price_without_prices_for_each_tool() {
        let day = date("2026-12-20");
        let mut peer = laptop(day);
        peer["periods"]["today"] = json!({
            "totalTokens": 100, "outputTokens": 20, "clients": {"codex": 100}, "cost": 2,
            "unpricedTokens": 0, "capabilities": {"tokenComponents": false},
        });
        let all = of(&json!([peer]), day);
        let local = own(day, 100);
        let range = all.add(Period::Today, range(&local));
        let pricing = range.pricing.unwrap();
        assert_eq!(pricing.pricing_totals(), (3.0, 0));
        assert_eq!(pricing.tools[&Tool::Codex].unpriced_tokens, 100);

        let mut wire = json!({"today": crate::hub_wire::model_period(&local).unwrap()});
        let mut history = json!({"daily": [], "monthly": []});
        assert!(all.add_to_file(&mut wire, &mut history));
        let today = &wire["today"];
        assert_eq!(today["costUsd"], 3.0);
        assert_eq!(today["unpricedTokens"], 0);
        assert_eq!(today["outputTokens"], 20);
        assert_eq!(today["unclassifiedTokens"], 80);
        assert_eq!(today["capabilities"]["tokenComponents"], false);
        assert_eq!(history["daily"][1]["outputTokens"], 20);
        assert_eq!(history["daily"][1]["unclassifiedTokens"], 80);
    }

    #[test]
    fn this_month_waits_for_peer_days_that_match_its_total() {
        let day = date("2026-12-20");
        let peer = laptop(day);
        let devices = json!([peer]);
        let now = time("2026-12-20T12:00:00Z");
        let mut all = AllDevices::default();
        all.sync(Some(feed(&devices, now)), None, (1, day), now);
        assert!(all.complete(&[Period::Month]));
        assert!(all.add_export_days(Period::Month, &mut vec![]).is_none());
        let all = of(&devices, day);
        let mut rows = Vec::new();
        all.add_export_days(Period::Month, &mut rows).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].total(), Some(30));
        assert_eq!(rows[1].total(), Some(50));
    }

    #[test]
    fn the_days_are_read_only_when_something_shows_them() {
        let day = date("2026-12-20");
        let devices = json!([laptop(day)]);
        let now = time("2026-12-20T12:00:00Z");
        let mut all = AllDevices::default();
        all.sync(Some(feed(&devices, now)), None, (1, day), now);
        let own = own(day, 100);
        let usage = |all: &AllDevices, period| all.add(period, range(&own)).shared.unwrap();
        assert_eq!(usage(&all, Period::Today).missing, 0);
        assert!(!all.wants_days());
        // Until they are here, the total says that a device is missing.
        assert_eq!(usage(&all, Period::Last7).missing, 1);
        assert!(all.wants_days());
        let history = DeviceHistories::read(&json!({ "devices": devices })).unwrap();
        assert!(all.sync(
            Some(feed(&devices, now)),
            Some(history.into()),
            (1, day),
            now
        ));
        all.read_at = Some(Instant::now());
        assert_eq!(usage(&all, Period::Last7).missing, 0);
        assert!(!all.wants_days());
        // A new device or a new day needs new ones.
        let mut other = laptop(day);
        other["deviceId"] = "other".into();
        let more = json!([laptop(day), other]);
        assert!(all.sync(Some(feed(&more, now)), None, (1, day), now));
        assert_eq!(usage(&all, Period::Last7).missing, 1);
        assert!(all.wants_days());
    }

    #[test]
    fn the_days_and_their_costs_add_up() {
        let day = date("2026-12-20");
        let before = date("2026-12-19");
        let all = of(&json!([laptop(day)]), day);
        let mut days = [before, day].map(|date| ChartDay {
            other_tokens: 0,
            date,
            tokens: Some(crate::usage::core_counts(100, 0)),
        });
        all.add_days(&mut days);
        assert_eq!(days[0].tokens, Some(crate::usage::core_counts(100, 30)));
        assert_eq!(days[1].tokens, Some(crate::usage::core_counts(100, 40)));
        assert_eq!(days[1].total(), Some(150));
        assert_eq!(all.dates().collect::<Vec<_>>(), [before, day]);
        let own = BTreeMap::from([(
            before,
            ActivityDayPrice {
                tokens: crate::usage::core_counts(100, 0),
                usd: 1.0,
                unpriced: 0,
            },
        )]);
        let prices = all.prices(Some(&own)).unwrap();
        assert_eq!(prices[&before].tokens, crate::usage::core_counts(100, 30));
        assert!((prices[&before].usd - 1.1).abs() < 1e-9);
        assert!(all.prices(None).is_none());
    }

    #[test]
    fn a_day_without_tool_breakdown_still_counts_as_activity() {
        let day = date("2026-12-20");
        let mut peer = laptop(day);
        peer["periods"]["today"] = json!({"totalTokens": 50});
        peer["history"]["daily"][0] = json!({"date":"2026-12-19","tokens":30});
        let all = of(&json!([peer]), day);
        let before = day.pred_opt().unwrap();
        let mut days = [before, day].map(|date| ChartDay {
            date,
            tokens: None,
            other_tokens: 0,
        });
        all.add_days(&mut days);
        assert_eq!(days.map(|day| day.total()), [Some(30), Some(50)]);
        assert_eq!(all.dates().collect::<Vec<_>>(), [before, day]);
    }
}
