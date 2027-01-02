mod everything;
mod schedule;

use super::all_devices::{AllDevices, Origin};
use super::file_picker::folder as choose_folder;
use super::native::HWND;
use super::{ChartDay, Period, RangeUsage, UsageView, atomic_file};
use crate::desktop_locale::{phrase, tokens_label};
use crate::desktop_look::rows::{button_row, card, menu_with, note};
use crate::usage::{DailyUsage, ModelUsage, Tool};
use chrono::{NaiveDate, Utc};
use eframe::egui::{Context, Ui};
use everything::Everything;
use schedule::{SELECT_FOLDER, Schedule};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

const WAITING: &str = "Waiting for current usage for the scheduled range.";
const MISSING_DEVICE: &str = "The usage of another device is missing, so nothing was exported.";
const WAITING_FOR_DEVICE: &str = "Waiting for the usage of another device.";
const RESULT_TIME: Duration = Duration::from_millis(1600);

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Format {
    Csv,
    Json,
}

impl Format {
    fn encode(self, export: &UsageExport) -> io::Result<Vec<u8>> {
        match self {
            Self::Csv => Ok(export.csv().into_bytes()),
            Self::Json => {
                let mut bytes = serde_json::to_vec_pretty(export)?;
                bytes.push(b'\n');
                Ok(bytes)
            }
        }
    }
}

/// What an export covers.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
enum Choice {
    /// Today, This Month, All Time and the days in one set of files.
    #[default]
    #[serde(rename = "all")]
    Everything,
    #[serde(untagged)]
    One(Period),
}

impl Choice {
    fn label(self) -> &'static str {
        match self {
            Self::Everything => "All ranges",
            Self::One(period) => period.label(),
        }
    }

    fn menu(&mut self, ui: &mut Ui, name: &str) {
        menu_with(ui, name, self.label(), |ui| {
            let periods = Period::HOME.into_iter().map(Self::One);
            for choice in std::iter::once(Self::Everything).chain(periods) {
                ui.selectable_value(self, choice, phrase(ui, choice.label()));
            }
        });
    }
}

/// Whose usage an export has, for people with a Hub.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Devices {
    All,
    #[default]
    This,
}

impl Devices {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All devices",
            Self::This => "This computer",
        }
    }

    fn menu(&mut self, ui: &mut Ui, name: &str) {
        menu_with(ui, name, self.label(), |ui| {
            for choice in [Self::All, Self::This] {
                ui.selectable_value(self, choice, phrase(ui, choice.label()));
            }
        });
    }

    fn view<'a>(self, own: UsageView<'a>, all: &'a AllDevices) -> UsageView<'a> {
        match self {
            Self::All if all.hub() => own.with(all),
            _ => own,
        }
    }
}

/// Whether another device that counts in `data` didn't report the range yet.
fn lacks_device(data: UsageView<'_>, choice: Choice) -> bool {
    let complete = |all: &AllDevices| match choice {
        Choice::Everything => all.complete(&[Period::Today, Period::Month, Period::AllTime]),
        Choice::One(period) => all.complete(&[period]),
    };
    data.others.is_some_and(|all| !complete(all))
}

#[derive(Deserialize)]
pub(super) struct BenchmarkRequest {
    pub(super) period: Period,
    pub(super) format: Format,
    pub(super) path: PathBuf,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Dimension {
    Total,
    Tool,
    Model,
    Day,
}

impl Dimension {
    fn name(self) -> &'static str {
        match self {
            Self::Total => "total",
            Self::Tool => "tool",
            Self::Model => "model",
            Self::Day => "day",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    dimension: Dimension,
    name: String,
    tool: Option<&'static str>,
    date: Option<NaiveDate>,
    tokens: u128,
    cost_usd: Option<f64>,
    unpriced_tokens: Option<u128>,
}

impl Row {
    fn new(
        dimension: Dimension,
        name: &str,
        tool: Option<&'static str>,
        date: Option<NaiveDate>,
        tokens: u128,
        pricing: Option<(f64, u128)>,
    ) -> Self {
        let cost_usd = pricing.and_then(|(cost, unpriced)| available_cost(tokens, cost, unpriced));
        Self {
            dimension,
            name: name.into(),
            tool,
            date,
            tokens,
            cost_usd,
            unpriced_tokens: pricing.map(|(_, unpriced)| unpriced),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageExport {
    schema_version: u8,
    period: &'static str,
    start_date: Option<NaiveDate>,
    end_date: Option<NaiveDate>,
    /// Set when other devices can be in it.
    #[serde(flatten)]
    origin: Option<Origin>,
    rows: Vec<Row>,
}

impl UsageExport {
    fn new(
        period: Period,
        today: NaiveDate,
        days: &[ChartDay],
        range: RangeUsage<'_>,
    ) -> Option<Self> {
        let totals = range.totals?;
        let mut rows = vec![Row::new(
            Dimension::Total,
            "All tools",
            None,
            None,
            range.tokens()?,
            range.pricing.map(|report| report.pricing_totals()),
        )];
        for (tool, tokens) in Tool::ALL.into_iter().zip(totals) {
            if !tool.is_core() && tokens == 0 {
                continue;
            }
            let key = tool.id();
            let pricing = range.pricing.map(|report| {
                let row = report.tools.get(&tool).copied().unwrap_or_default();
                model_price(row)
            });
            rows.push(Row::new(
                Dimension::Tool,
                key,
                Some(key),
                None,
                tokens,
                pricing,
            ));
            if let Some(models) = range.pricing.and_then(|report| report.models.get(&tool)) {
                for (name, row) in models {
                    rows.push(Row::new(
                        Dimension::Model,
                        name,
                        Some(key),
                        None,
                        u128::from(row.tokens.total()),
                        Some(model_price(*row)),
                    ));
                }
            }
        }
        let loose = range.pricing.map(|report| &report.unsorted.models);
        for (name, row) in loose.into_iter().flatten() {
            let tokens = u128::from(row.tokens.total());
            let price = Some(model_price(*row));
            rows.push(Row::new(Dimension::Model, name, None, None, tokens, price));
        }
        for day in days {
            if let Some(tokens) = day.tokens {
                for (tool, tokens) in Tool::ALL.into_iter().zip(tokens) {
                    // A tool that is switched off isn't in the total of every range.
                    let left_out = tokens > 0 && totals[tool.index()] == 0;
                    if left_out || (!tool.is_core() && tokens == 0) {
                        continue;
                    }
                    let key = tool.id();
                    rows.push(Row::new(
                        Dimension::Day,
                        key,
                        Some(key),
                        Some(day.date),
                        u128::from(tokens),
                        None,
                    ));
                }
            }
            if day.other_tokens > 0 {
                rows.push(Row::new(
                    Dimension::Day,
                    "unclassified",
                    None,
                    Some(day.date),
                    day.other_tokens,
                    None,
                ));
            }
        }
        let dates = period.dates(today).map(|(first, last)| {
            let first = days.first().map_or(first, |day| first.min(day.date));
            let last = days.last().map_or(last, |day| last.max(day.date));
            (first, last)
        });
        Some(Self {
            schema_version: 1,
            period: period_key(period),
            start_date: dates.map(|(first, _)| first),
            end_date: dates.map(|(_, last)| last),
            origin: None,
            rows,
        })
    }

    /// Names the number of devices, if the others count.
    fn from(mut self, data: UsageView<'_>) -> Self {
        self.origin = data.others.map(AllDevices::origin);
        self
    }

    fn csv(&self) -> String {
        let mut csv = String::from(
            "\u{feff}period,dimension,name,tokens,cost_usd,tool,date,unpriced_tokens,start_date,end_date\r\n",
        );
        for row in &self.rows {
            let _ = write!(csv, "{},{},", self.period, row.dimension.name());
            csv_text(&mut csv, &row.name);
            let _ = write!(csv, ",{},", row.tokens);
            if let Some(cost) = row.cost_usd {
                let _ = write!(csv, "{cost}");
            }
            let _ = write!(csv, ",{},", row.tool.unwrap_or_default());
            if let Some(date) = row.date {
                let _ = write!(csv, "{date}");
            }
            csv.push(',');
            if let Some(unpriced) = row.unpriced_tokens {
                let _ = write!(csv, "{unpriced}");
            }
            csv.push(',');
            if let Some(date) = self.start_date {
                let _ = write!(csv, "{date}");
            }
            csv.push(',');
            if let Some(date) = self.end_date {
                let _ = write!(csv, "{date}");
            }
            csv.push_str("\r\n");
        }
        csv
    }
}

fn available_cost(tokens: u128, cost: f64, unpriced: u128) -> Option<f64> {
    (cost.is_finite() && (cost > 0.0 || unpriced < tokens || tokens == 0)).then_some(cost)
}

fn model_price(row: ModelUsage) -> (f64, u128) {
    (row.cost_usd, u128::from(row.unpriced_tokens))
}

fn period_key(period: Period) -> &'static str {
    match period {
        Period::Today => "today",
        Period::Yesterday => "yesterday",
        Period::Month => "month",
        Period::Last30 => "last30",
        Period::AllTime => "allTime",
        Period::Last7 => "last7",
        Period::Week => "week",
    }
}

fn csv_text(output: &mut String, text: &str) {
    // Model IDs are already validated. Keep the CSV safe if labels are added later.
    let quote = text.contains([',', '"', '\r', '\n']);
    if quote {
        output.push('"');
    }
    if text.trim_start().starts_with(['=', '+', '-', '@']) || text.starts_with(['\t', '\r', '\n']) {
        output.push('\'');
    }
    if quote {
        output.push_str(&text.replace('"', "\"\""));
        output.push('"');
    } else {
        output.push_str(text);
    }
}

pub(super) struct Settings {
    choice: Choice,
    devices: Devices,
    pending: Option<Pending>,
    message: Option<&'static str>,
    /// Whether the last manual export worked, shown on its button for a moment.
    result: Option<(bool, Instant)>,
    schedule: Schedule,
}

struct Pending {
    result: Receiver<io::Result<bool>>,
    scheduled: bool,
}

enum Destination {
    File(Format, PathBuf),
    Folder(PathBuf),
}

pub(super) enum Completed {
    Manual(bool),
    Scheduled(&'static str),
}

#[derive(Clone, Copy)]
pub(super) struct Freshness {
    pub(super) snapshot: bool,
    pub(super) history: bool,
    pub(super) recent: bool,
    pub(super) lifetime: bool,
}

impl Freshness {
    pub(super) fn covers(&self, period: Period) -> bool {
        self.snapshot
            && match period {
                Period::Today => self.recent,
                Period::Month => self.history && self.recent,
                Period::AllTime => self.lifetime,
                _ => self.history,
            }
    }
}

impl Destination {
    /// Returns whether any file changed.
    fn write(self, data: &UsageExport) -> io::Result<bool> {
        match self {
            Self::File(format, path) => {
                atomic_file::write(&path, &format.encode(data)?)?;
                Ok(true)
            }
            Self::Folder(folder) => {
                // It can be gone since the last time.
                std::fs::create_dir_all(&folder)?;
                let csv = Format::Csv.encode(data)?;
                let json = Format::Json.encode(data)?;
                let basename = format!("token-monitor-{}", data.period);
                atomic_file::write_all_if_changed(&[
                    (folder.join(format!("{basename}.csv")), csv),
                    (folder.join(format!("{basename}.json")), json),
                ])
            }
        }
    }
}

impl Settings {
    pub(super) fn new(state_root: &Path) -> Self {
        Self {
            choice: Choice::default(),
            devices: Devices::default(),
            pending: None,
            message: None,
            result: None,
            schedule: Schedule::open(state_root),
        }
    }

    pub(super) fn poll(&mut self) -> Option<Completed> {
        let pending = self.pending.as_ref()?;
        let written = match pending.result.try_recv() {
            Err(TryRecvError::Empty) => return None,
            result => result.ok().and_then(Result::ok),
        };
        let outcome = if pending.scheduled {
            let (message, outcome) = match written {
                Some(true) => ("Updated scheduled files.", "updated"),
                Some(false) => ("Scheduled files are up to date.", "unchanged"),
                None => (
                    "Could not update the scheduled files. Will retry.",
                    "failed",
                ),
            };
            self.schedule.complete(message);
            Completed::Scheduled(outcome)
        } else {
            self.result = Some((written.is_some(), Instant::now() + RESULT_TIME));
            Completed::Manual(written.is_some())
        };
        self.pending = None;
        Some(outcome)
    }

    fn write(
        &mut self,
        job: impl FnOnce() -> io::Result<bool> + Send + 'static,
        scheduled: bool,
        ctx: &Context,
    ) {
        let (send, receive) = channel();
        let wake = ctx.clone();
        let started = thread::Builder::new()
            .name("usage-export".into())
            .spawn(move || {
                let _ = send.send(job());
                wake.request_repaint_of(eframe::egui::ViewportId::ROOT);
            })
            .is_ok();
        self.launched(started.then_some(receive), scheduled, ctx);
    }

    /// Follows a started export, or waits for the next scheduled time if none could start.
    fn launched(
        &mut self,
        result: Option<Receiver<io::Result<bool>>>,
        scheduled: bool,
        ctx: &Context,
    ) {
        if scheduled {
            self.schedule.started();
        }
        if let Some(result) = result {
            self.pending = Some(Pending { result, scheduled });
        } else if scheduled {
            self.schedule
                .complete("Could not start the scheduled export. Will retry.");
            ctx.request_repaint();
        } else {
            self.result = Some((false, Instant::now() + RESULT_TIME));
        }
    }

    pub(super) fn benchmark(&mut self, req: BenchmarkRequest, data: UsageView<'_>, ctx: &Context) {
        let (days, range) = data.selected_range(req.period);
        if self.pending.is_none()
            && let Some(export) = UsageExport::new(req.period, data.today, &days, range)
        {
            let file = Destination::File(req.format, req.path);
            self.write(move || file.write(&export), false, ctx);
        }
    }

    pub(super) fn schedule_enabled(&self) -> bool {
        self.schedule.enabled()
    }

    pub(super) fn in_progress(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn check_schedule(
        &mut self,
        data: UsageView<'_>,
        all: &AllDevices,
        days: Option<&DailyUsage>,
        freshness: Freshness,
        ctx: &Context,
    ) {
        if self.pending.is_some() {
            return;
        }
        let Some((choice, folder)) = self.schedule.due(ctx) else {
            return;
        };
        let folder = folder.to_owned();
        let data = self.schedule.devices().view(data, all);
        if lacks_device(data, choice) {
            self.schedule.status(WAITING_FOR_DEVICE);
            return;
        }
        let period = match choice {
            Choice::One(period) => period,
            Choice::Everything => {
                let current = [Period::Today, Period::Month, Period::AllTime]
                    .into_iter()
                    .all(|period| freshness.covers(period));
                if !current || data.recent.is_none() {
                    self.schedule.status(WAITING);
                    return;
                }
                match Everything::new(data, days) {
                    Ok(all) => self.write(move || all.write(&folder, Utc::now()), true, ctx),
                    Err(everything::Missing::Usage) => self.schedule.status(WAITING),
                    Err(everything::Missing::Device) => self.schedule.status(WAITING_FOR_DEVICE),
                }
                return;
            }
        };
        let current = freshness.covers(period)
            && data.snapshot.is_some()
            && (data.recent.is_some() || !matches!(period, Period::Today | Period::Month));
        if current {
            let Some((days, range)) = data.export_range(period) else {
                self.schedule.status(WAITING_FOR_DEVICE);
                return;
            };
            if let Some(export) = UsageExport::new(period, data.today, &days, range) {
                let export = export.from(data);
                let files = Destination::Folder(folder);
                self.write(move || files.write(&export), true, ctx);
                return;
            }
        }
        self.schedule.status(WAITING);
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        owner: HWND,
        data: UsageView<'_>,
        all: &AllDevices,
        days: Option<&DailyUsage>,
    ) {
        card(ui, "Data export", |ui| {
            self.schedule.ui(ui, owner, all.hub());
            self.choice.menu(ui, "Manual export range");
            if all.hub() {
                self.devices.menu(ui, "Manual export devices");
            }
            self.manual_ui(ui, owner, self.devices.view(data, all), days);
        });
    }

    fn manual_ui(
        &mut self,
        ui: &mut Ui,
        owner: HWND,
        data: UsageView<'_>,
        days: Option<&DailyUsage>,
    ) {
        // The other choice needs all three of its ranges, and All Time is the last one to arrive.
        let period = match self.choice {
            Choice::Everything => Period::AllTime,
            Choice::One(period) => period,
        };
        let range = data.for_period(period);
        let ready = match self.choice {
            Choice::Everything => {
                range.totals.is_some() && data.for_period(Period::Month).totals.is_some()
            }
            Choice::One(_) => range.totals.is_some(),
        };
        if ready && self.choice == Choice::Everything {
            note(ui, "Today, This Month, All Time and a table of the days.");
        } else if ready && let Some(tokens) = range.tokens() {
            let has_price = range.pricing.is_some_and(|report| {
                let (cost, unpriced) = report.pricing_totals();
                available_cost(tokens, cost, unpriced).is_some()
            });
            let price = if has_price {
                "Costs in USD"
            } else {
                "Costs unavailable"
            };
            let count = tokens_label(ui, tokens);
            note(ui, format!("{count} · {}", phrase(ui, price)));
        } else {
            note(ui, "Usage is unavailable for this range.");
        }
        let available = ready && self.pending.is_none();
        let remaining = self
            .result
            .map(|(saved, until)| (saved, until.saturating_duration_since(Instant::now())))
            .filter(|(_, left)| !left.is_zero());
        let label = match remaining {
            Some((saved, left)) => {
                ui.ctx().request_repaint_after(left);
                if saved { "Exported" } else { "Export failed" }
            }
            None => "Manual export…",
        };
        let clicked = button_row(ui, "CSV / JSON", label, available).clicked();
        let range = if clicked && self.choice != Choice::Everything {
            data.export_range(period)
        } else {
            None
        };
        if clicked
            && (lacks_device(data, self.choice)
                || self.choice != Choice::Everything && range.is_none())
        {
            self.message = Some(MISSING_DEVICE);
        } else if clicked {
            match choose_folder(owner, phrase(ui, SELECT_FOLDER)) {
                Ok(Some(folder)) => {
                    self.message = None;
                    let missing = "Usage is unavailable for this range.";
                    if self.choice == Choice::Everything {
                        match Everything::new(data, days) {
                            Ok(all) => {
                                self.write(move || all.write(&folder, Utc::now()), false, ui.ctx())
                            }
                            Err(everything::Missing::Usage) => self.message = Some(missing),
                            Err(everything::Missing::Device) => self.message = Some(MISSING_DEVICE),
                        }
                    } else if let Some(export) = range.and_then(|(chart, range)| {
                        UsageExport::new(period, data.today, &chart, range)
                    }) {
                        let export = export.from(data);
                        let files = Destination::Folder(folder);
                        self.write(move || files.write(&export), false, ui.ctx());
                    } else {
                        self.message = Some(missing);
                    }
                }
                Ok(None) => self.message = None,
                Err(message) => self.message = Some(message),
            }
        }
        if let Some(message) = self.message {
            note(ui, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::range_totals;
    use super::*;
    use crate::usage::{ModelReport, Snapshot, Tokens};
    use std::collections::BTreeMap;

    #[test]
    fn schedule_waits_for_each_report_its_range_uses() {
        let mut ready = Freshness {
            snapshot: true,
            history: false,
            recent: true,
            lifetime: false,
        };
        assert!(ready.covers(Period::Today));
        assert!(!ready.covers(Period::Month));
        assert!(!ready.covers(Period::AllTime));
        ready.history = true;
        assert!(ready.covers(Period::Month));
        assert!(ready.covers(Period::Last30));
        ready.lifetime = true;
        assert!(ready.covers(Period::AllTime));
        ready.snapshot = false;
        assert!(Period::HOME.into_iter().all(|period| !ready.covers(period)));
    }

    #[test]
    fn keeps_a_free_model_distinct_from_a_model_without_pricing() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let model = |value, unpriced_tokens| ModelUsage {
            tokens: Tokens {
                input: value,
                ..Tokens::default()
            },
            unpriced_tokens,
            cost_usd: 0.0,
        };
        let report = ModelReport {
            unsorted: Default::default(),
            day: today,
            tools: BTreeMap::from([(Tool::Codex, model(12, 5))]),
            models: BTreeMap::from([(
                Tool::Codex,
                BTreeMap::from([
                    ("test-free".into(), model(7, 0)),
                    ("test-unpriced".into(), model(5, 5)),
                ]),
            )]),
            timing: None,
        };
        let range = RangeUsage {
            shared: None,
            totals: Some(report.tool_totals()),
            pricing: Some(&report),
        };
        let data = UsageExport::new(Period::AllTime, today, &[], range).unwrap();
        let json = serde_json::to_value(&data).unwrap();
        assert_eq!(json["rows"][0]["costUsd"], 0.0);
        assert_eq!(json["rows"][0]["unpricedTokens"], 5);
        assert_eq!(json["rows"][2]["costUsd"], 0.0);
        assert!(json["rows"][3]["costUsd"].is_null());
        assert!(data.csv().contains("allTime,model,test-free,7,0,codex"));
        assert!(data.csv().contains("allTime,model,test-unpriced,5,,codex"));
    }

    #[test]
    fn csv_text_quotes_delimiters_and_keeps_formula_prefix_inside_the_field() {
        let mut output = String::new();
        csv_text(&mut output, "=value,\"text\"");
        assert_eq!(output, "\"'=value,\"\"text\"\"\"");
    }

    #[test]
    fn single_day_week_and_month_still_need_the_same_history_as_home() {
        // The first day of both a week and a month.
        let today = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
        let snapshot = Snapshot {
            day: today,
            total: 5,
            tools: BTreeMap::from([(
                Tool::Codex,
                Tokens {
                    input: 5,
                    ..Tokens::default()
                },
            )]),
            sessions: Vec::new(),
        };
        let view = UsageView::current(today, Some(&snapshot), None, None, None);
        for period in [Period::Week, Period::Month] {
            let days = view.days(period);
            let totals = range_totals(&days);
            assert_eq!(totals, Some(crate::usage::core_counts(5, 0)));
            assert!(UsageExport::new(period, today, &days, view.range(period, totals)).is_none());
        }
    }
}
