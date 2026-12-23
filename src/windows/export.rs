mod schedule;

use super::{
    ChartDay, Period, RangeUsage, UsageView, atomic_file, collection_settings::note, format_tokens,
};
use crate::usage::{ModelUsage, Tool};
use chrono::NaiveDate;
use eframe::egui::{self, Context, Ui};
use schedule::{Schedule, choose_folder};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;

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
            totals.into_iter().sum(),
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
        for day in days {
            if let Some(tokens) = day.tokens {
                for (tool, tokens) in Tool::ALL.into_iter().zip(tokens) {
                    if !tool.is_core() && tokens == 0 {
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
        }
        let dates = period.dates(today);
        Some(Self {
            schema_version: 1,
            period: period_key(period),
            start_date: dates.map(|(first, _)| first),
            end_date: dates.map(|(_, last)| last),
            rows,
        })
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
    period: Option<Period>,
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
                let csv = Format::Csv.encode(data)?;
                let json = Format::Json.encode(data)?;
                let basename = format!("token-monitor-{}", data.period);
                atomic_file::write_pair_if_changed([
                    (&folder.join(format!("{basename}.csv")), &csv),
                    (&folder.join(format!("{basename}.json")), &json),
                ])
            }
        }
    }
}

impl Settings {
    pub(super) fn new(state_root: &Path) -> Self {
        Self {
            period: None,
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
        data: UsageExport,
        destination: Destination,
        scheduled: bool,
        ctx: &Context,
    ) {
        let (send, receive) = channel();
        let wake = ctx.clone();
        let started = thread::Builder::new()
            .name("usage-export".into())
            .spawn(move || {
                let _ = send.send(destination.write(&data));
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
            self.write(export, Destination::File(req.format, req.path), false, ctx);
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
        freshness: Freshness,
        ctx: &Context,
    ) {
        if self.pending.is_some() {
            return;
        }
        let Some((period, folder)) = self.schedule.due(ctx) else {
            return;
        };
        let current = freshness.covers(period)
            && data.snapshot.is_some()
            && (data.recent.is_some() || !matches!(period, Period::Today | Period::Month));
        if current {
            let (days, range) = data.selected_range(period);
            if let Some(export) = UsageExport::new(period, data.today, &days, range) {
                self.write(export, Destination::Folder(folder.to_owned()), true, ctx);
                return;
            }
        }
        self.schedule
            .status("Waiting for current usage for the scheduled range.");
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, owner: HWND, home: Period, data: UsageView<'_>) {
        ui.heading("Data export");
        self.schedule.ui(ui, owner);
        let mut selected = self.period.unwrap_or(home);
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Manual export range");
            egui::ComboBox::from_id_salt("export-range")
                .selected_text(selected.label())
                .show_ui(ui, |ui| {
                    for period in Period::HOME {
                        if ui
                            .selectable_value(&mut selected, period, period.label())
                            .clicked()
                        {
                            self.period = Some(period);
                        }
                    }
                })
                .response
                .labelled_by(label.id);
        });
        let (days, range) = data.selected_range(selected);
        if let Some(totals) = range.totals {
            let tokens = totals.into_iter().sum::<u128>();
            let has_price = range.pricing.is_some_and(|report| {
                let (cost, unpriced) = report.pricing_totals();
                available_cost(tokens, cost, unpriced).is_some()
            });
            let price = if has_price {
                "Costs in USD"
            } else {
                "Costs unavailable"
            };
            note(ui, format!("{} tokens · {price}", format_tokens(tokens)));
        } else {
            note(ui, "Usage is unavailable for this range.");
        }
        let available = range.totals.is_some() && self.pending.is_none();
        let remaining = self
            .result
            .map(|(saved, until)| (saved, until.saturating_duration_since(Instant::now())))
            .filter(|(_, left)| !left.is_zero());
        let label = match remaining {
            Some((saved, left)) => {
                ui.ctx().request_repaint_after(left);
                if saved {
                    "Exported ✓"
                } else {
                    "Export failed"
                }
            }
            None => "Manual export…",
        };
        let clicked = ui
            .horizontal_wrapped(|ui| {
                note(ui, "CSV / JSON");
                ui.add_enabled(available, egui::Button::new(label))
                    .clicked()
            })
            .inner;
        if clicked && let Some(export) = UsageExport::new(selected, data.today, &days, range) {
            match choose_folder(owner) {
                Ok(folder) => {
                    self.message = None;
                    if let Some(folder) = folder {
                        self.write(export, Destination::Folder(folder), false, ui.ctx());
                    }
                }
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
            day: today,
            tools: BTreeMap::from([(Tool::Codex, model(12, 5))]),
            models: BTreeMap::from([(
                Tool::Codex,
                BTreeMap::from([
                    ("test-free".into(), model(7, 0)),
                    ("test-unpriced".into(), model(5, 5)),
                ]),
            )]),
        };
        let range = RangeUsage {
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
        let today = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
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
