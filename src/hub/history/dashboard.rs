use super::parse_date;
use crate::hub::devices::day_models;
use crate::hub::{DeviceAccounting, DeviceReport, DeviceSummary};
use crate::session_history::SessionRange;
use crate::usage::ModelTotal;
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(crate) mod trends;

/// The newest days that keep their models. No range is longer than 30 days.
const MODEL_DAYS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DerivedRange {
    Yesterday,
    Week,
    Last7,
    Last30,
}

impl DerivedRange {
    /// The same range in the local views, so every device covers the same days.
    pub(crate) fn local(self) -> SessionRange {
        match self {
            Self::Yesterday => SessionRange::Yesterday,
            Self::Week => SessionRange::ThisWeek,
            Self::Last7 => SessionRange::Last7Days,
            Self::Last30 => SessionRange::Last30Days,
        }
    }

    pub(crate) fn bounds(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        self.local().bounds(today)
    }
}

#[derive(Debug)]
pub(crate) struct DeviceHistories(BTreeMap<String, Option<DeviceHistory>>);

impl DeviceHistories {
    pub(crate) fn read(document: &Value) -> Option<Self> {
        let mut devices = BTreeMap::new();
        for row in document["devices"].as_array()? {
            let id = row["deviceId"].as_str()?;
            if id.trim().is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
                return None;
            }
            if devices
                .insert(id.to_owned(), DeviceHistory::read(row))
                .is_some()
            {
                return None;
            }
        }
        Some(Self(devices))
    }

    pub(crate) fn matches(&self, devices: &[DeviceSummary]) -> bool {
        self.0.len() == devices.len() && devices.iter().all(|row| self.0.contains_key(&row.id))
    }

    pub(crate) fn devices(&self) -> impl Iterator<Item = (&str, &DeviceHistory)> {
        self.0
            .iter()
            .filter_map(|(id, history)| Some((&**id, history.as_ref()?)))
    }

    pub(crate) fn device(&self, id: &str) -> Option<&DeviceHistory> {
        self.0.get(id)?.as_ref()
    }
}

#[derive(Debug)]
pub(crate) struct DeviceHistory {
    overview: Option<OverviewDays>,
    trends: Option<Arc<trends::TrendDays>>,
    /// The tokens and the models of the newest days.
    models: BTreeMap<NaiveDate, (u64, Box<[ModelTotal]>)>,
    /// The same days with the costs of their tools and models.
    reports: BTreeMap<NaiveDate, DeviceReport>,
    /// The rows of the history for a file. Few people need them, so they are packed.
    #[cfg(windows)]
    packed: Vec<u8>,
    missing_detail: Arc<[NaiveDate]>,
    snapshot_day: Option<NaiveDate>,
    ends_at: Option<DateTime<Utc>>,
    zone: Option<chrono_tz::Tz>,
    cutoff: Option<NaiveDate>,
    snapshot_today: Option<DeviceAccounting>,
    retained_activity: bool,
    pub recap: crate::recap::History,
    #[cfg(windows)]
    lifetime_counts: Option<(u64, crate::usage::OverviewCounts)>,
    #[cfg(windows)]
    complete_dates: bool,
    #[cfg(windows)]
    lifetime_model: Option<String>,
}

#[cfg(windows)]
fn pack(history: &Value) -> Vec<u8> {
    let rows = serde_json::json!({
        "daily": super::export_rows(&history["daily"], "date", true),
        "monthly": super::export_rows(&history["monthly"], "month", true),
        "dailyTotals": super::export_rows(&history["dailyTotals"], "date", false),
    });
    let rows = serde_json::to_vec(&rows).unwrap_or_default();
    zstd::stream::encode_all(&rows[..], 1).unwrap_or_default()
}

#[derive(Debug)]
struct OverviewDays {
    days: BTreeMap<NaiveDate, DeviceAccounting>,
    incomplete_daily: bool,
}

impl DeviceHistory {
    fn read(row: &Value) -> Option<Self> {
        if row["historyAvailable"] != true {
            return None;
        }
        let history = &row["history"];
        let trends = history["daily"]
            .as_array()
            .and_then(|rows| trends::read(rows))
            .map(Arc::new);
        let overview = Self::overview_days(history);
        if overview.is_none() && trends.is_none() {
            return None;
        }
        let retained_activity = ["daily", "monthly", "dailyTotals"].iter().any(|key| {
            history[*key]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
        }) || [
            &history["dailyTotalsOmitted"],
            &history["summary"]["activeDays"],
            &history["summary"]["totalTokens"],
        ]
        .iter()
        .any(|value| value.as_u64().is_some_and(|count| count > 0));
        let missing_detail = history["dailyTotals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let date = parse_date(row["date"].as_str()?)?;
                let compact = trends::TrendAmount::read(row)?;
                let detailed = trends.as_ref().and_then(|days| days.get(&date));
                let missing = detailed.map_or(compact.tokens > 0 || compact.usd > 0.0, |day| {
                    compact.tokens > day.total.tokens
                });
                missing.then_some(date)
            })
            .collect();
        let mut models = BTreeMap::new();
        let mut reports = BTreeMap::new();
        for day in history["daily"].as_array().into_iter().flatten() {
            let Some(date) = day["date"].as_str().and_then(parse_date) else {
                continue;
            };
            if let Some(day) = day_models(day) {
                models.insert(date, day);
                if models.len() > MODEL_DAYS {
                    models.pop_first();
                }
            }
            if let Some(day) = DeviceReport::day(day) {
                reports.insert(date, day);
                if reports.len() > MODEL_DAYS {
                    reports.pop_first();
                }
            }
        }
        let clock = &row["periodWindows"];
        Some(Self {
            overview,
            trends,
            models,
            reports,
            #[cfg(windows)]
            packed: pack(history),
            missing_detail,
            snapshot_day: clock["today"]["key"].as_str().and_then(parse_date),
            ends_at: clock["today"]["endsAt"]
                .as_str()
                .and_then(|value| value.parse().ok()),
            zone: clock["timeZone"]
                .as_str()
                .and_then(|zone| zone.parse().ok()),
            cutoff: row["historyThrough"].as_str().and_then(parse_date),
            retained_activity,
            snapshot_today: DeviceAccounting::read(&row["retainedToday"]),
            recap: crate::recap::History::read(history),
            #[cfg(windows)]
            lifetime_counts: crate::hub::devices::count(&history["summary"]["totalTokens"]).map(
                |tokens| {
                    let summary = &history["summary"];
                    (
                        tokens,
                        crate::usage::OverviewCounts {
                            messages: crate::hub::devices::count(&summary["messages"]),
                            active_ms: crate::hub::devices::count(&summary["activeTimeMs"]),
                        },
                    )
                },
            ),
            #[cfg(windows)]
            complete_dates: history["summary"]["activeDaysComplete"] == true
                && history["dailyTotals"].is_array()
                && history["dailyTotalsOmitted"].as_u64().unwrap_or(0) == 0,
            #[cfg(windows)]
            lifetime_model: history["summary"]["favoriteModel"]
                .as_str()
                .filter(|name| !name.is_empty())
                .map(|name| crate::scanner_report::canonical_model_label(name).into_owned()),
        })
    }

    pub(crate) fn trend_days(&self) -> Option<(&Arc<trends::TrendDays>, &Arc<[NaiveDate]>)> {
        let days = self
            .trends
            .as_ref()
            .filter(|days| !days.is_empty() || !self.retained_activity)?;
        Some((days, &self.missing_detail))
    }

    fn overview_days(history: &Value) -> Option<OverviewDays> {
        let omitted = history["dailyTotalsOmitted"].as_u64().unwrap_or(0);
        let compact = history["dailyTotals"]
            .as_array()
            .filter(|_| history["summary"]["activeDaysComplete"] == true && omitted == 0);
        let days = match (history["daily"].as_array(), compact) {
            (Some(rows), _) => read_days(rows)?,
            (None, Some(_)) => BTreeMap::new(),
            (None, None) => return None,
        };
        let incomplete_daily = compact.is_none()
            && (omitted > 0
                || history["summary"]["activeDays"]
                    .as_u64()
                    .is_some_and(|count| count > days.len() as u64)
                || history["dailyTotals"].as_array().is_some_and(|totals| {
                    totals.iter().any(|row| {
                        row["date"]
                            .as_str()
                            .and_then(parse_date)
                            .is_none_or(|day| !days.contains_key(&day))
                    })
                })
                || (days.is_empty()
                    && history["monthly"]
                        .as_array()
                        .is_some_and(|rows| !rows.is_empty())));
        let days = if let Some(totals) = compact {
            let compact = read_days(totals)?;
            // Compact totals can cover dates outside the detailed window. Retain
            // the detail on matching totals and keep larger compact totals intact.
            let mut merged = compact;
            for (date, mut row) in days {
                let tokens = merged.get(&date).map_or(0, |value| value.tokens);
                if row.tokens > tokens {
                    return None;
                }
                if row.tokens == tokens {
                    if let Some(compact) = merged.get(&date) {
                        if row.cost_usd.is_none() {
                            row.cost_usd.clone_from(&compact.cost_usd);
                        }
                        row.unpriced_tokens = row.unpriced_tokens.max(compact.unpriced_tokens);
                    }
                    merged.insert(date, row);
                }
            }
            merged
        } else {
            days
        };
        Some(OverviewDays {
            days,
            incomplete_daily,
        })
    }

    pub(crate) fn today(&self, now: DateTime<Utc>) -> Option<NaiveDate> {
        let snapshot_day = self.snapshot_day?;
        if now < self.ends_at? {
            Some(snapshot_day)
        } else {
            Some(now.with_timezone(&self.zone?).date_naive())
        }
    }

    pub(crate) fn next_day_change(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.snapshot_day?;
        let end = self.ends_at?;
        if end > now {
            return Some(end);
        }
        let zone = self.zone?;
        let day = now.with_timezone(&zone).date_naive();
        // Find midnight in the producer's calendar. A local day is not always
        // 24 hours, and a transition can make local midnight ambiguous.
        let mut low = now.timestamp_millis();
        let mut high = (now + chrono::TimeDelta::hours(36)).timestamp_millis();
        if DateTime::from_timestamp_millis(high)?
            .with_timezone(&zone)
            .date_naive()
            == day
        {
            return None;
        }
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if DateTime::from_timestamp_millis(middle)?
                .with_timezone(&zone)
                .date_naive()
                == day
            {
                low = middle;
            } else {
                high = middle;
            }
        }
        DateTime::from_timestamp_millis(high)
    }

    pub(crate) fn derived<'a>(
        &'a self,
        device: &'a DeviceSummary,
        range: DerivedRange,
        now: DateTime<Utc>,
    ) -> Option<BTreeMap<NaiveDate, &'a DeviceAccounting>> {
        let overview = self.overview.as_ref()?;
        let Some(today) = self.today(now) else {
            let all_time_zero = device
                .raw_accounting("allTime")
                .is_some_and(|value| value.tokens == 0 && !has_activity(value));
            let has_native_activity = ["today", "month"]
                .into_iter()
                .filter_map(|period| device.raw_accounting(period))
                .any(has_activity);
            let has_retained_activity = self.retained_activity
                || overview.days.values().any(has_activity)
                || self.snapshot_today.as_ref().is_some_and(has_activity);
            return (all_time_zero && !has_native_activity && !has_retained_activity)
                .then(BTreeMap::new);
        };
        let (first, through) = range.bounds(today)?;
        // The paired roster can update Today without publishing new History.
        // Keep its value on the observed date when that period expires.
        let live = device.observation_day.zip(device.raw_accounting("today"));
        let retained = self.snapshot_day.zip(self.snapshot_today.as_ref());
        let today_row = live.or(retained).filter(|(day, _)| *day <= today);
        let mut selected = overview
            .days
            .range(first..=through)
            .map(|(&day, usage)| (day, usage))
            .collect::<BTreeMap<_, _>>();
        if let Some((day, usage)) = today_row
            && (first..=through).contains(&day)
            && selected
                .get(&day)
                .is_none_or(|saved| usage.tokens >= saved.tokens)
        {
            selected.insert(day, usage);
        }
        if overview.incomplete_daily && selected.len() != (through - first).num_days() as usize + 1
        {
            return None;
        }
        if let Some(cutoff) = self.cutoff
            && through > cutoff
            && today_row.is_none_or(|(day, _)| day != through || cutoff.succ_opt() != Some(day))
        {
            return None;
        }
        Some(selected)
    }

    /// The tools and models behind `derived` with their costs.
    pub(crate) fn report(
        &self,
        device: &DeviceSummary,
        range: DerivedRange,
        now: DateTime<Utc>,
    ) -> Option<DeviceReport> {
        let mut sum = DeviceReport::default();
        for (day, usage) in self.derived(device, range, now)? {
            let live = device.raw_accounting("today");
            let known = if live.is_some_and(|live| std::ptr::eq(live, usage)) {
                device.report("today")
            } else {
                self.reports.get(&day)
            };
            match known.filter(|report| report.tokens() == usage.tokens) {
                Some(report) => sum.add(report),
                None => sum.add(&DeviceReport::without_models(usage)),
            }
        }
        Some(sum)
    }

    /// The exported days and months, with live periods replacing older copies.
    #[cfg(windows)]
    pub(crate) fn export_rows(
        &self,
        device: &DeviceSummary,
        now: DateTime<Utc>,
    ) -> Option<(NaiveDate, Value)> {
        let rows = zstd::stream::decode_all(&self.packed[..]).ok()?;
        let mut rows: Value = serde_json::from_slice(&rows).ok()?;
        let day = device
            .observation_day
            .or_else(|| self.today(now))
            .or_else(|| device.observed_at.map(|at| at.date_naive()))
            .filter(|day| day.signed_duration_since(now.date_naive()).num_days().abs() <= 1)?;
        let today = device.accounting("today", now)?;
        let month = device.accounting("month", now)?;
        let live = crate::hub_wire::export_device_day(day, device.report("today")?, today)?;
        let mut live_month =
            crate::hub_wire::export_device_day(day, device.report("month")?, month)?;
        live_month.as_object_mut()?.remove("date");
        let month = day.format("%Y-%m").to_string();
        live_month["month"] = month.clone().into();

        let mut daily = BTreeMap::new();
        for row in rows["daily"].as_array_mut()?.drain(..) {
            daily.insert(parse_date(row["date"].as_str()?)?, row);
        }
        for mut row in rows["dailyTotals"].as_array_mut()?.drain(..) {
            let date = parse_date(row["date"].as_str()?)?;
            if daily
                .get(&date)
                .is_none_or(|detail| row["tokens"].as_u64() > detail["tokens"].as_u64())
            {
                row["tokenComponentsAvailable"] = false.into();
                row["unclassifiedTokens"] = row["tokens"].clone();
                daily.insert(date, row);
            }
        }
        if daily
            .get(&day)
            .is_none_or(|saved| today.tokens >= saved["tokens"].as_u64().unwrap_or(0))
        {
            daily.insert(day, live);
        }
        let monthly = rows["monthly"].as_array_mut()?;
        monthly.retain(|row| {
            row["month"]
                .as_str()
                .is_some_and(|stored| stored < month.as_str())
        });
        monthly.push(live_month);
        rows["daily"] = daily.into_values().collect::<Vec<_>>().into();
        rows.as_object_mut()?.remove("dailyTotals");
        Some((day, rows))
    }

    /// Each retained day's accounting, including totals without a tool breakdown.
    pub(crate) fn accounting_days(&self) -> impl Iterator<Item = (NaiveDate, &DeviceAccounting)> {
        let days = self.overview.iter().flat_map(|overview| &overview.days);
        days.map(|(&day, usage)| (day, usage))
    }

    #[cfg(windows)]
    pub(crate) fn day_counts(
        &self,
        day: NaiveDate,
        expected: u64,
    ) -> Option<crate::usage::OverviewCounts> {
        if self.cutoff.is_some_and(|cutoff| cutoff < day) {
            return None;
        }
        let saved = self.overview.as_ref()?.days.get(&day)?;
        (saved.tokens == expected).then_some(saved.counts)
    }

    #[cfg(windows)]
    pub(crate) fn counts(
        &self,
        period: &str,
        device: &DeviceSummary,
        expected: u64,
        now: DateTime<Utc>,
    ) -> Option<crate::usage::OverviewCounts> {
        use crate::usage::OverviewCounts;
        if period == "allTime" {
            let (tokens, counts) = self.lifetime_counts?;
            return (tokens == expected).then_some(counts);
        }
        let through = self.today(now).or(device.observation_day)?;
        if self.cutoff.is_some_and(|cutoff| cutoff < through) {
            return None;
        }
        let start = match period {
            "today" => through,
            "month" => crate::usage::month_start(through),
            _ => return None,
        };
        let days = self.overview.as_ref()?.days.range(start..=through);
        let mut seen = false;
        let mut tokens = 0_u128;
        let mut counts = OverviewCounts::ZERO;
        for (_, day) in days {
            seen = true;
            tokens += u128::from(day.tokens);
            counts = counts.add(day.counts);
        }
        (seen && tokens == u128::from(expected)).then_some(counts)
    }

    #[cfg(windows)]
    pub(crate) fn lifetime_days(
        &self,
        expected: u64,
    ) -> Option<impl Iterator<Item = (NaiveDate, u128)> + '_> {
        let days = self.accounting_days();
        let total: u128 = days.map(|(_, usage)| u128::from(usage.tokens)).sum();
        (self.complete_dates && self.overview.is_some() && total == u128::from(expected)).then(
            || {
                self.accounting_days()
                    .map(|(day, usage)| (day, u128::from(usage.tokens)))
            },
        )
    }

    #[cfg(windows)]
    pub(crate) fn lifetime_model(&self, expected: u64) -> Option<&str> {
        let (tokens, _) = self.lifetime_counts?;
        (tokens == expected).then_some(self.lifetime_model.as_deref()?)
    }

    /// The models behind `derived`, or nothing when a day with usage has no models that match it.
    pub(crate) fn models(
        &self,
        device: &DeviceSummary,
        range: DerivedRange,
        now: DateTime<Utc>,
    ) -> Option<Vec<ModelTotal>> {
        let mut rows = Vec::new();
        let days = self.derived(device, range, now)?.into_iter();
        for (day, usage) in days.filter(|(_, usage)| usage.tokens > 0) {
            let live = device.raw_accounting("today");
            let models = if live.is_some_and(|live| std::ptr::eq(live, usage)) {
                device.models("today")?
            } else {
                let (tokens, models) = self.models.get(&day)?;
                (*tokens == usage.tokens).then_some(models)?
            };
            rows.extend_from_slice(models);
        }
        Some(rows)
    }
}

fn has_activity(accounting: &DeviceAccounting) -> bool {
    accounting.tokens > 0
        || accounting
            .cost_usd
            .as_ref()
            .and_then(serde_json::Number::as_f64)
            .is_some_and(|cost| cost > 0.0)
}

fn read_days(rows: &[Value]) -> Option<BTreeMap<NaiveDate, DeviceAccounting>> {
    let mut days = BTreeMap::new();
    for row in rows {
        let day = parse_date(row["date"].as_str()?)?;
        if days.insert(day, DeviceAccounting::read_day(row)?).is_some() {
            return None;
        }
    }
    Some(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn crossing_midnight_keeps_producer_dates_and_overlays_the_original_today() {
        let now = "2026-03-09T06:00:00Z".parse().unwrap();
        let wire = json!({"devices": [
            {"deviceId":"east", "historyAvailable":true,
             "historyThrough":"2026-03-07",
             "periodWindows":{"timeZone":"America/New_York", "today":{"key":"2026-03-08", "endsAt":"2026-03-09T04:00:00Z"}},
             "retainedToday":{"totalTokens":100},
             "history":{"daily":[{"date":"2026-03-08", "tokens":80}]}},
            {"deviceId":"west", "historyAvailable":true,
             "periodWindows":{"timeZone":"Pacific/Honolulu", "today":{"key":"2026-03-08", "endsAt":"2026-03-09T10:00:00Z"}},
             "periods":{"today":{"totalTokens":110}},
             "history":{"daily":[{"date":"2026-03-07", "tokens":30},{"date":"2026-03-08", "tokens":120}]}}
        ]});
        let history = DeviceHistories::read(&wire).unwrap();
        let devices = DeviceSummary::read(&wire["devices"], now);
        assert!(history.matches(&devices));
        let east = history
            .device("east")
            .unwrap()
            .derived(&devices[0], DerivedRange::Yesterday, now)
            .unwrap();
        let west = history
            .device("west")
            .unwrap()
            .derived(&devices[1], DerivedRange::Yesterday, now)
            .unwrap();
        assert_eq!(east[&parse_date("2026-03-08").unwrap()].tokens, 100);
        assert_eq!(west[&parse_date("2026-03-07").unwrap()].tokens, 30);
        assert_eq!(
            history
                .device("west")
                .unwrap()
                .next_day_change(now)
                .unwrap(),
            "2026-03-09T10:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(
            history
                .device("east")
                .unwrap()
                .next_day_change(now)
                .unwrap(),
            "2026-03-10T04:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        let week = history
            .device("west")
            .unwrap()
            .derived(&devices[1], DerivedRange::Week, now)
            .unwrap();
        assert_eq!(week[&parse_date("2026-03-08").unwrap()].tokens, 120);
        assert!(
            history
                .device("east")
                .unwrap()
                .derived(&devices[0], DerivedRange::Week, now)
                .is_none()
        );
    }

    #[test]
    fn disabled_or_conflicting_history_is_unavailable_even_with_rows() {
        let wire = json!({"devices":[
            {"deviceId":"disabled", "historyAvailable":false, "history":{"daily":[{"date":"2026-03-08","tokens":70}]}},
            {"deviceId":"duplicate", "historyAvailable":true, "history":{"daily":[{"date":"2026-03-08","tokens":80},{"date":"2026-03-08","tokens":81}]}},
            {"deviceId":"empty", "historyAvailable":true, "history":{"daily":[]}}
        ]});
        let history = DeviceHistories::read(&wire).unwrap();
        assert!(history.device("disabled").is_none());
        assert!(history.device("duplicate").is_none());
        assert!(
            history
                .device("empty")
                .unwrap()
                .overview
                .as_ref()
                .unwrap()
                .days
                .is_empty()
        );
    }

    #[test]
    fn invalid_compact_totals_do_not_hide_valid_trends() {
        let history = DeviceHistory::read(&json!({
            "historyAvailable": true,
            "history": {
                "daily": [{"date":"2026-03-08","tokens":100}],
                "dailyTotals": [{"date":"2026-03-08","tokens":80}],
                "summary": {"activeDaysComplete":true}
            }
        }))
        .unwrap();
        assert!(history.overview.is_none());
        assert_eq!(
            history
                .trends
                .unwrap()
                .values()
                .next()
                .unwrap()
                .total
                .tokens,
            100
        );
    }

    #[test]
    fn compact_only_usage_is_not_empty_detailed_history() {
        let mut row = json!({
            "historyAvailable": true,
            "history": {"daily": []}
        });
        let yesterday = parse_date("2026-12-15").unwrap();
        let today = parse_date("2026-12-16").unwrap();
        let idle = DeviceHistory::read(&row).unwrap();
        let (days, missing) = idle.trend_days().unwrap();
        assert!(days.is_empty() && missing.is_empty());
        row["history"]["dailyTotals"] = json!([{"date": today, "tokens": 5}]);
        assert!(DeviceHistory::read(&row).unwrap().trend_days().is_none());

        row["history"]["daily"] = json!([{"date": yesterday, "tokens": 10}]);
        let mixed = DeviceHistory::read(&row).unwrap();
        let (days, missing) = mixed.trend_days().unwrap();
        assert!(days.contains_key(&yesterday));
        assert_eq!(missing.as_ref(), &[today]);
    }

    #[test]
    fn detailed_capability_and_compact_price_survive_equal_token_rows() {
        let wire = json!({"historyAvailable":true,"history":{
            "daily":[{"date":"2026-03-08","tokens":100,"tokenComponentsAvailable":true},
                     {"date":"2026-03-09","tokens":80,"tokenComponentsAvailable":false,"outputTokens":5}],
            "dailyTotals":[{"date":"2026-03-08","tokens":100,"cost":0.25,"unpricedTokens":4},
                           {"date":"2026-03-09","tokens":80}],
            "summary":{"activeDaysComplete":true}
        }});
        let device = DeviceHistory::read(&wire).unwrap();
        let days = device.overview.unwrap().days;
        let known = &days[&parse_date("2026-03-08").unwrap()];
        assert!(known.token_components);
        assert_eq!(
            known.cost_usd.as_ref().and_then(serde_json::Number::as_f64),
            Some(0.25)
        );
        assert_eq!(known.unpriced_tokens, Some(4));
        assert!(!days[&parse_date("2026-03-09").unwrap()].token_components);
    }

    #[test]
    fn expired_time_zone_without_an_observed_date_does_not_manufacture_a_window() {
        let now = "2026-03-09T06:00:00Z".parse().unwrap();
        let history = DeviceHistory::read(&json!({
            "historyAvailable":true, "history":{"daily":[]},
            "periodWindows":{"timeZone":"America/New_York","today":{"endsAt":"2026-03-09T04:00:00Z"}}
        })).unwrap();
        assert_eq!(history.today(now), None);
        assert_eq!(history.next_day_change(now), None);
    }

    #[test]
    fn known_omissions_do_not_turn_missing_days_into_zero_usage() {
        let now = "2026-03-09T12:00:00Z".parse().unwrap();
        let mut row = json!({
            "deviceId": "peer",
            "historyAvailable": true,
            "historyThrough": "2026-03-08",
            "periodWindows": {"timeZone":"UTC", "today":{"key":"2026-03-09","endsAt":"2026-03-10T00:00:00Z"}},
            "periods":{"today":{"totalTokens":0},"allTime":{"totalTokens":100}},
            "history":{"daily":[],"monthly":[{"month":"2026-03","tokens":100}]}
        });
        let peer = &DeviceSummary::read(&json!([row]), now)[0];
        let monthly_only = DeviceHistory::read(&row).unwrap();
        assert!(
            monthly_only
                .derived(peer, DerivedRange::Yesterday, now)
                .is_none()
        );

        row["history"]["daily"] = json!([{"date":"2026-03-08","tokens":20}]);
        row["history"]["dailyTotalsOmitted"] = json!(1);
        let incomplete = DeviceHistory::read(&row).unwrap();
        let yesterday = incomplete
            .derived(peer, DerivedRange::Yesterday, now)
            .unwrap();
        assert_eq!(yesterday[&parse_date("2026-03-08").unwrap()].tokens, 20);
        assert!(incomplete.derived(peer, DerivedRange::Last7, now).is_none());
    }

    #[test]
    fn paired_today_corrections_survive_midnight_on_the_observed_date() {
        let mut row = json!({
            "deviceId":"peer",
            "historyAvailable":true,
            "historyThrough":"2026-03-07",
            "periodWindows":{"timeZone":"UTC","today":{"key":"2026-03-08","endsAt":"2026-03-09T00:00:00Z"}},
            "periods":{"today":{"totalTokens":100}},
            "history":{"daily":[{"date":"2026-03-08","tokens":40}]}
        });
        let history = DeviceHistory::read(&row).unwrap();
        let day = parse_date("2026-03-08").unwrap();
        for tokens in [60, 150] {
            row["periods"]["today"]["totalTokens"] = json!(tokens);
            for (clock, range) in [
                ("2026-03-08T23:59:00Z", DerivedRange::Last7),
                ("2026-03-09T00:01:00Z", DerivedRange::Yesterday),
            ] {
                let now = clock.parse().unwrap();
                let roster = DeviceSummary::read(&json!([row]), now);
                let result = history.derived(&roster[0], range, now).unwrap();
                assert_eq!(result[&day].tokens, tokens);
            }
        }
    }

    #[test]
    fn fall_back_day_next_change_uses_producer_zone_midnight() {
        let history = DeviceHistory::read(&json!({
            "historyAvailable": true,
            "history": {"daily": []},
            "periodWindows": {
                "timeZone": "America/New_York",
                "today": {"key": "2026-10-31", "endsAt": "2026-11-01T04:00:00Z"}
            }
        }))
        .unwrap();
        let expected: DateTime<Utc> = "2026-11-02T05:00:00Z".parse().unwrap();
        assert_eq!(
            history.next_day_change("2026-11-01T04:00:00Z".parse().unwrap()),
            Some(expected)
        );
        assert_eq!(
            history.next_day_change("2026-11-01T07:30:00Z".parse().unwrap()),
            Some(expected)
        );
    }
}
