//! Keeps verified model totals current between full scans.
//!
//! A Today scan already reports tokens and cost for every model used today. The
//! wider ranges only change by the difference between two readings of Today, so
//! they can follow it without scanning older usage again. Anything that cannot
//! be reconciled exactly is refused, and the caller asks for a full scan.

use super::*;
use crate::scanner_report::Timing;

type Rows = BTreeMap<Tool, BTreeMap<String, ModelUsage>>;

fn row<'a>(models: &'a Rows, tool: Tool, label: &str) -> Option<&'a ModelUsage> {
    models.get(&tool)?.get(label)
}

fn add_row(models: &mut Rows, tool: Tool, model: &str, usage: ModelUsage) -> Option<()> {
    models
        .entry(tool)
        .or_default()
        .entry(tool.shared_model(model).into_owned())
        .or_default()
        .add(usage)
        .ok()
}

fn report(day: NaiveDate, models: Rows, timing: Option<Timing>) -> Option<ModelReport> {
    let mut tools = BTreeMap::<Tool, ModelUsage>::new();
    for (&tool, rows) in &models {
        let sum = tools.entry(tool).or_default();
        for usage in rows.values() {
            sum.add(*usage).ok()?;
        }
    }
    Some(ModelReport {
        unsorted: Default::default(),
        day,
        tools,
        models,
        timing,
    })
}

/// Reads Today by model. Costs here are the scanner's own totals and carry no
/// provenance until [`price_today`] checks them against a verified report.
pub(super) fn live_models(scan: &Report, day: NaiveDate) -> Option<ModelReport> {
    let mut models = Rows::new();
    let mut timing = Timing::default();
    for entry in &scan.entries {
        let tokens = entry.tokens().ok()?;
        if let Some(timed) = entry.timed(tokens) {
            timing.add(&entry.client.tool.shared_model(&entry.model), timed);
        }
        let usage = ModelUsage {
            tokens,
            cost_usd: entry.cost.unwrap_or(0.0),
            unpriced_tokens: entry.cost.map_or(tokens.total(), |_| 0),
        };
        add_row(&mut models, entry.client.tool, &entry.model, usage)?;
    }
    report(day, models, Some(timing))
}

/// Reads Today out of the All Time graph. Refused unless the graph reproduces
/// every model used today, since a later turn would otherwise be counted twice
/// or lost when the report moves.
pub(super) fn verified_today(graph: &Graph, models: &ModelReport) -> Option<ModelReport> {
    let mut today = Rows::new();
    let mut totals = BTreeMap::<_, Tokens>::new();
    for (date, entry) in graph
        .contributions
        .iter()
        .flat_map(|day| day.clients.iter().map(|entry| (day.date, entry)))
    {
        let tool = entry.client.tool;
        let usage = entry.usage().ok()?;
        let label = tool.shared_model(&entry.model_id);
        totals
            .entry((tool, label))
            .or_default()
            .add(usage.tokens)
            .ok()?;
        if date == models.day {
            add_row(&mut today, tool, &entry.model_id, usage)?;
        }
    }
    today
        .iter()
        .flat_map(|(&tool, rows)| rows.keys().map(move |label| (tool, label.as_str())))
        .all(|key| {
            row(&models.models, key.0, key.1).map(|usage| usage.tokens)
                == totals
                    .get(&(key.0, std::borrow::Cow::Borrowed(key.1)))
                    .copied()
        })
        .then_some(today)
        .and_then(|today| report(models.day, today, None))
}

/// Applies known pricing coverage to a live reading of Today. The flag is false
/// when some usage has no verified coverage yet. Those tokens stay unpriced.
fn price_today(
    live: &ModelReport,
    verified: &ModelReport,
    wider: &ModelReport,
) -> Option<(ModelReport, bool)> {
    let mut known = true;
    let mut models = live.models.clone();
    for (&tool, rows) in &mut models {
        for (label, usage) in rows {
            // A row without tokens says nothing about its price.
            let used = |report: &ModelReport| {
                row(&report.models, tool, label)
                    .copied()
                    .filter(|row| row.tokens.total() > 0)
            };
            let total = usage.tokens.total();
            let previous = used(verified);
            if let Some(previous) = previous.filter(|row| row.tokens == usage.tokens) {
                *usage = previous;
                continue;
            }
            let coverage = previous.or_else(|| used(wider));
            known &= coverage.is_some() || total == 0;
            // Unrelated models share the last label, so one cannot vouch for another.
            if label != OTHER_MODELS
                && coverage.is_some_and(|row| row.unpriced_tokens == 0)
                && usage.unpriced_tokens == 0
            {
                continue;
            }
            let added = previous.and_then(|row| {
                let added = usage.tokens.checked_sub(row.tokens)?.total();
                crate::scanner_report::known_cost(
                    row.cost_usd,
                    row.tokens.total().into(),
                    row.unpriced_tokens.into(),
                )
                .then_some((row, added))
            });
            (usage.cost_usd, usage.unpriced_tokens) = match added {
                Some((row, added)) => (row.cost_usd, row.unpriced_tokens + added),
                None => {
                    known &= previous.is_none_or(|row| row.cost_usd == 0.0);
                    (0.0, total)
                }
            };
        }
    }
    Some((report(live.day, models, live.timing.clone())?, known))
}

/// Replaces the `before` reading of Today inside a wider report with `after`.
fn shift(wide: &ModelReport, before: &ModelReport, after: &ModelReport) -> Option<ModelReport> {
    let mut models = wide.models.clone();
    for (&tool, rows) in &before.models {
        for (label, old) in rows.iter().filter(|(_, old)| old.tokens.total() > 0) {
            let new = row(&after.models, tool, label);
            if new.is_some_and(|new| {
                new.tokens == old.tokens
                    && new.cost_usd == old.cost_usd
                    && new.unpriced_tokens == old.unpriced_tokens
            }) {
                continue;
            }
            let usage = models.get_mut(&tool)?.get_mut(label)?;
            let total = usage.tokens.total();
            let uncovered = total > 0 && usage.unpriced_tokens == total;
            usage.tokens = usage.tokens.checked_sub(old.tokens)?;
            if uncovered {
                usage.unpriced_tokens = usage.tokens.total();
            } else {
                usage.unpriced_tokens = usage.unpriced_tokens.checked_sub(old.unpriced_tokens)?;
                let cost = usage.cost_usd - old.cost_usd;
                // Summing in a different order can leave a rounding remainder.
                if cost < -1e-9 * old.cost_usd.max(1.0) {
                    return None;
                }
                usage.cost_usd = cost.max(0.0);
            }
            if let Some(&new) = new {
                let mut new = new;
                if uncovered {
                    new.cost_usd = 0.0;
                    new.unpriced_tokens = new.tokens.total();
                }
                usage.add(new).ok()?;
            }
            if usage.tokens.total() == 0 {
                models.get_mut(&tool)?.remove(label);
            }
        }
    }
    for (&tool, rows) in &after.models {
        for (label, new) in rows {
            let added = row(&before.models, tool, label).is_none_or(|old| old.tokens.total() == 0);
            if added && new.tokens.total() > 0 {
                let usage = models
                    .entry(tool)
                    .or_default()
                    .entry(label.clone())
                    .or_default();
                let total = usage.tokens.total();
                let mut new = *new;
                if total > 0 && usage.unpriced_tokens == total {
                    new.cost_usd = 0.0;
                    new.unpriced_tokens = new.tokens.total();
                }
                usage.add(new).ok()?;
            }
        }
    }
    // Without both readings, the wider range keeps the timing it had.
    let timing = wide.timing.clone().map(|mut wide| {
        if let Some((before, after)) = before.timing.as_ref().zip(after.timing.as_ref())
            && let Some(mut rest) = wide.all.delta(before.all)
        {
            rest.add(after.all);
            wide.all = rest;
            // Only the speed of the models today is ever used.
            wide.models.clear();
        }
        wide
    });
    report(wide.day, models, timing)
}

fn tool_tokens(report: &ModelReport) -> ByTool<u64> {
    Tool::ALL.map(|tool| {
        report
            .tools
            .get(&tool)
            .map_or(0, |usage| usage.tokens.total())
    })
}

impl RecentModelReports {
    /// Whether a scan that ran while usage was being written would hide cost
    /// this report still has. Sources that never match leave the same usage
    /// unpriced every time, so their scans are still accepted.
    pub(crate) fn outprices(&self, scan: &Self) -> bool {
        !scan.graph_matched && scan.month.pricing_totals().1 > self.month.pricing_totals().1
    }

    /// Moves every range that includes Today to a newer or older reading of it.
    /// Returns whether all models have verified prices, or `None` with the
    /// report unchanged when the readings cannot be reconciled.
    pub(crate) fn follow(&mut self, live: &ModelReport) -> Option<bool> {
        if self.today.day != live.day {
            return None;
        }
        let (today, known) = price_today(live, &self.today, &self.month)?;
        let month = shift(&self.month, &self.today, &today)?;
        let mut ranges = std::mem::take(&mut self.ranges);
        ranges.retain_mut(|(range, report)| {
            if range
                .bounds(live.day)
                .is_none_or(|(_, last)| last != live.day)
            {
                return true;
            }
            shift(report, &self.today, &today)
                .map(|next| *report = next)
                .is_some()
        });
        self.ranges = ranges;
        // Message counts and active time wait for the next full scan.
        let used_today = today.tools.values().any(|usage| usage.tokens.total() > 0);
        if !self.overview.is_empty() && (used_today || self.overview.contains_key(&live.day)) {
            let counts = self
                .overview
                .get(&live.day)
                .map_or_else(OverviewCounts::default, |day| day.counts);
            let mut parts = [0; 4];
            for usage in today.tools.values() {
                for (sum, part) in parts.iter_mut().zip(dashboard_token_parts(&usage.tokens)) {
                    *sum += part;
                }
            }
            self.overview.insert(
                live.day,
                OverviewDay {
                    tokens: tool_tokens(&today),
                    counts,
                    parts,
                },
            );
        }
        self.month = month;
        self.today = today;
        Some(known)
    }
}

/// Moves All Time to another reading of Today. See [`RecentModelReports::follow`].
pub(crate) fn follow_lifetime(
    models: &mut ModelReport,
    verified: &mut ModelReport,
    overview: Option<&mut LifetimeOverview>,
    live: &ModelReport,
) -> Option<bool> {
    if models.day != live.day {
        return None;
    }
    let (today, known) = price_today(live, verified, models)?;
    *models = shift(models, verified, &today)?;
    if let Some(overview) = overview {
        overview.follow(&today);
    }
    *verified = today;
    Some(known)
}

impl LifetimeOverview {
    fn follow(&mut self, today: &ModelReport) {
        let day = today.day;
        let current = tool_tokens(today);
        if self.today != current {
            self.counts = OverviewCounts::default();
        }
        self.today = current;
        let tokens = self.today.into_iter().map(u128::from).sum();
        if self.date_tokens.get(&day) != Some(&tokens) {
            Arc::make_mut(&mut self.date_tokens).insert(day, tokens);
        }
        self.peak_tokens = self.peak_tokens.max(tokens);
        if tokens > 0 && self.active_dates.last() != Some(&day) {
            let mut dates = std::mem::take(&mut self.active_dates).into_vec();
            dates.push(day);
            self.current_streak = dates
                .iter()
                .rev()
                .zip(std::iter::successors(Some(day), |day| day.pred_opt()))
                .take_while(|(date, day)| **date == *day)
                .count();
            self.active_dates = dates.into();
        }
        if let Some(year) = &mut self.year {
            year.set(day, &today.tools);
        }
        if let Some(days) = &mut self.days {
            let models = today.models.iter().flat_map(|(&tool, rows)| {
                rows.iter()
                    .map(move |(model, row)| ((tool, model.clone()), *row))
            });
            days.insert(day, models.collect());
        }
        let (usd, unpriced) = today.pricing_totals();
        if usd.is_finite() {
            self.activity_prices.insert(
                day,
                ActivityDayPrice {
                    tokens: self.today,
                    usd,
                    unpriced,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(input: u64, cost_usd: f64, unpriced_tokens: u64) -> ModelUsage {
        ModelUsage {
            tokens: Tokens {
                input,
                ..Tokens::default()
            },
            cost_usd,
            unpriced_tokens,
        }
    }

    fn day() -> NaiveDate {
        "2026-12-17".parse().unwrap()
    }

    fn models(rows: &[(&str, ModelUsage)]) -> ModelReport {
        let mut models = Rows::new();
        for &(model, usage) in rows {
            add_row(&mut models, Tool::Codex, model, usage).unwrap();
        }
        report(day(), models, None).unwrap()
    }

    fn recent(today: ModelReport, month: ModelReport) -> RecentModelReports {
        let older = models(&[("gpt-5.4", usage(7, 0.7, 0))]);
        RecentModelReports {
            overview: BTreeMap::from([(
                day(),
                OverviewDay {
                    tokens: tool_tokens(&today),
                    counts: OverviewCounts {
                        messages: Some(4),
                        active_ms: Some(9),
                    },
                    parts: [0; 4],
                },
            )]),
            ranges: vec![
                (SessionRange::Yesterday, older),
                (SessionRange::Last7Days, month.clone()),
            ],
            graph_matched: true,
            today,
            month,
        }
    }

    fn row_of<'a>(report: &'a ModelReport, model: &str) -> &'a ModelUsage {
        row(&report.models, Tool::Codex, model).unwrap()
    }

    #[test]
    fn wider_ranges_follow_today_in_both_directions() {
        let mut reports = recent(
            models(&[("gpt-5.4", usage(100, 1.0, 0))]),
            models(&[
                ("gpt-5.4", usage(1_000, 10.0, 0)),
                ("gpt-5.3-codex", usage(50, 0.5, 0)),
            ]),
        );
        // A model used earlier this month already has verified prices.
        let newer = models(&[
            ("gpt-5.4", usage(140, 1.4, 0)),
            ("gpt-5.3-codex", usage(20, 0.2, 0)),
        ]);
        assert_eq!(reports.follow(&newer), Some(true));
        assert_eq!(reports.today.tool_totals()[Tool::Codex.index()], 160);
        assert_eq!(reports.month.tool_totals()[Tool::Codex.index()], 1_110);
        let (cost, unpriced) = reports.month.pricing_totals();
        assert!((cost - 11.1).abs() < 1e-9);
        assert_eq!(unpriced, 0);
        assert_eq!(row_of(&reports.month, "gpt-5.3-codex").tokens.input, 70);
        assert_eq!(
            reports
                .range(SessionRange::Yesterday)
                .unwrap()
                .tool_totals()[0],
            7
        );
        let wide = reports.range(SessionRange::Last7Days).unwrap();
        assert_eq!(wide.tool_totals()[Tool::Codex.index()], 1_110);
        let overview = &reports.overview[&day()];
        assert_eq!(overview.tokens[Tool::Codex.index()], 160);
        assert_eq!(overview.parts, [160, 0, 0, 0]);
        assert_eq!(overview.counts.messages, Some(4));

        // A report can finish after a newer turn than the displayed Today.
        let older = models(&[("gpt-5.4", usage(100, 1.0, 0))]);
        assert_eq!(reports.follow(&older), Some(true));
        assert_eq!(reports.month.tool_totals()[Tool::Codex.index()], 1_050);
        assert!((reports.month.pricing_totals().0 - 10.5).abs() < 1e-9);
    }

    #[test]
    fn wider_ranges_take_over_the_timing_of_today_once_it_is_known() {
        let timing = |tokens, ms| {
            let all = Counters {
                timed_tokens: tokens,
                timed_output_tokens: tokens / 10,
                total_duration_ms: ms,
            };
            Some(Timing {
                all,
                ..Default::default()
            })
        };
        let row = [("gpt-5.4", usage(100, 1.0, 0))];
        let report = |timing| ModelReport {
            unsorted: Default::default(),
            timing,
            ..models(&row)
        };
        let month = report(timing(1_000, 500));
        for (before, after, shifted) in [
            (timing(100, 50), timing(300, 90), timing(1_200, 540)),
            // A graph has no timing, so nothing may be counted twice.
            (None, timing(300, 90), timing(1_000, 500)),
            (timing(2_000, 50), timing(300, 90), timing(1_000, 500)),
        ] {
            let shifted_month = shift(&month, &report(before), &report(after)).unwrap();
            assert_eq!(shifted_month.timing, shifted);
        }
        assert_eq!(shift(&models(&row), &month, &month).unwrap().timing, None);
    }

    #[test]
    fn unverified_prices_are_never_reported_as_cost() {
        let mut reports = recent(
            models(&[
                ("gpt-5.4", usage(100, 1.0, 0)),
                ("private-model", usage(30, 0.0, 30)),
            ]),
            models(&[
                ("gpt-5.4", usage(100, 1.0, 0)),
                ("private-model", usage(80, 0.0, 80)),
            ]),
        );
        let live = models(&[
            ("gpt-5.4", usage(100, 9.0, 0)),
            ("private-model", usage(40, 5.0, 0)),
            ("gpt-9-new", usage(10, 2.0, 0)),
        ]);
        assert_eq!(reports.follow(&live), Some(false));
        assert_eq!(reports.today.pricing_totals(), (1.0, 50));
        assert_eq!(reports.month.pricing_totals(), (1.0, 100));
        assert_eq!(row_of(&reports.month, "private-model").unpriced_tokens, 90);

        // The new model stays unverified until a full scan replaces the report.
        let live = models(&[
            ("gpt-5.4", usage(110, 1.1, 0)),
            ("private-model", usage(40, 5.0, 0)),
            ("gpt-9-new", usage(15, 3.0, 0)),
        ]);
        reports.follow(&live).unwrap();
        assert_eq!(reports.today.pricing_totals(), (1.1, 55));
    }

    #[test]
    fn readings_that_do_not_reconcile_leave_the_report_alone() {
        let month = models(&[("gpt-5.4", usage(90, 0.9, 0))]);
        let mut reports = recent(models(&[("gpt-5.4", usage(100, 1.0, 0))]), month);
        assert_eq!(
            reports.follow(&models(&[("gpt-5.4", usage(120, 1.2, 0))])),
            None
        );
        assert_eq!(reports.today.tool_totals()[Tool::Codex.index()], 100);
        assert_eq!(reports.month.tool_totals()[Tool::Codex.index()], 90);
        assert_eq!(reports.ranges.len(), 2);

        let mut tomorrow = models(&[("gpt-5.4", usage(1, 0.1, 0))]);
        tomorrow.day = day().succ_opt().unwrap();
        assert_eq!(reports.follow(&tomorrow), None);
    }

    #[test]
    fn all_time_follows_the_first_turn_of_the_day() {
        let dates = ["2026-12-13", "2026-12-15", "2026-12-16"];
        let mut total = models(&[("gpt-5.4", usage(500, 5.0, 0))]);
        let mut overview = LifetimeOverview {
            today: empty_tool_counts(),
            counts: OverviewCounts::ZERO,
            peak_tokens: 300,
            active_dates: dates.map(|date| date.parse().unwrap()).into(),
            dates_complete: true,
            date_tokens: Default::default(),
            current_streak: 0,
            favorite_model: None,
            activity_prices: BTreeMap::new(),
            year: Some(YearUsage::new(BTreeMap::new())),
            days: None,
            archive: None,
            recap_note: None,
        };
        let live = models(&[("gpt-5.4", usage(400, 4.0, 0))]);
        let mut verified = models(&[]);
        assert_eq!(
            follow_lifetime(&mut total, &mut verified, Some(&mut overview), &live),
            Some(true)
        );
        assert_eq!(total.pricing_totals(), (9.0, 0));
        assert_eq!(overview.peak_tokens, 400);
        assert_eq!(overview.current_streak, 3);
        assert_eq!(overview.active_dates.len(), 4);
        assert_eq!(overview.activity_prices[&day()].usd, 4.0);
        let year = overview.year.unwrap().days;
        assert_eq!(year[&day()][&Tool::Codex].cost_usd, 4.0);
        assert_eq!(verified.pricing_totals(), (4.0, 0));
    }

    #[test]
    fn a_model_first_seen_by_the_full_scan_keeps_its_unpriced_tokens() {
        let mut reports = recent(
            models(&[("gpt-5.4", usage(100, 1.0, 0)), ("new", usage(10, 0.0, 10))]),
            models(&[("gpt-5.4", usage(100, 1.0, 0)), ("new", usage(10, 0.0, 10))]),
        );
        // The displayed Today was read before the new model appeared.
        let older = models(&[("gpt-5.4", usage(100, 1.0, 0))]);
        assert_eq!(reports.follow(&older), Some(true));
        assert!(row(&reports.month.models, Tool::Codex, "new").is_none());
        let newer = models(&[("gpt-5.4", usage(100, 1.0, 0)), ("new", usage(10, 3.0, 0))]);
        assert_eq!(reports.follow(&newer), Some(false));
        assert_eq!(reports.today.pricing_totals(), (1.0, 10));
        assert_eq!(reports.month.pricing_totals(), (1.0, 10));
    }

    #[test]
    fn unpriced_and_shared_rows_never_borrow_a_price() {
        // Moving back across an unpriced turn keeps every other cost.
        let rows = [
            ("gpt-5.4", usage(100, 1.0, 0)),
            ("free", usage(30, 0.0, 30)),
        ];
        let mut reports = recent(models(&rows), models(&rows));
        let older = models(&[("gpt-5.4", usage(100, 1.0, 0)), ("free", usage(20, 0.0, 0))]);
        assert_eq!(reports.follow(&older), Some(true));
        assert_eq!(reports.today.pricing_totals(), (1.0, 20));

        // Two unrecognized identifiers land in the same row.
        let rows = [("/custom/a", usage(50, 0.5, 0))];
        let mut reports = recent(models(&rows), models(&rows));
        let live = models(&[
            ("/custom/a", usage(50, 0.5, 0)),
            ("/custom/b", usage(20, 8.0, 0)),
        ]);
        assert_eq!(reports.follow(&live), Some(true));
        assert_eq!(reports.today.pricing_totals(), (0.5, 20));
    }

    #[test]
    fn a_model_listed_before_its_first_tokens_can_still_be_followed() {
        let rows = [("gpt-5.4", usage(100, 1.0, 0))];
        let mut reports = recent(models(&rows), models(&rows));
        let listed = models(&[("gpt-5.4", usage(100, 1.0, 0)), ("new", usage(0, 0.0, 0))]);
        assert_eq!(reports.follow(&listed), Some(true));
        let used = models(&[("gpt-5.4", usage(100, 1.0, 0)), ("new", usage(10, 3.0, 0))]);
        assert_eq!(reports.follow(&used), Some(false));
        assert_eq!(reports.month.pricing_totals(), (1.0, 10));
        assert_eq!(reports.month.tool_totals()[Tool::Codex.index()], 110);
    }

    #[test]
    fn a_scan_interrupted_by_new_usage_does_not_hide_known_cost() {
        let priced = [("gpt-5.4", usage(100, 1.0, 0))];
        let current = recent(models(&priced), models(&priced));
        let unpriced = [("gpt-5.4", usage(110, 0.0, 110))];
        let mut scan = recent(models(&unpriced), models(&unpriced));
        // A clean scan always wins, even when it finds less pricing.
        assert!(!current.outprices(&scan));
        scan.graph_matched = false;
        assert!(current.outprices(&scan));
        // A source that never matches keeps getting fresh reports.
        assert!(!scan.outprices(&scan));
    }

    #[test]
    fn a_day_without_usage_stays_out_of_the_overview() {
        let mut reports = recent(models(&[]), models(&[("gpt-5.4", usage(9, 0.9, 0))]));
        let yesterday = day().pred_opt().unwrap();
        let entry = reports.overview.remove(&day()).unwrap();
        reports.overview.insert(yesterday, entry);
        assert_eq!(reports.follow(&models(&[])), Some(true));
        assert!(!reports.overview.contains_key(&day()));
    }

    #[test]
    fn all_time_needs_a_graph_that_reproduces_todays_models() {
        let graph = |input: u64| -> Graph {
            serde_json::from_value(serde_json::json!({"contributions": [
                {"date": "2026-12-16", "clients": [{"client": "codex", "modelId": "gpt-5.4",
                    "tokens": {"input": 40, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                        "reasoning": 0},
                    "cost": 0.4, "costProvenance": {"kind": "estimated"}}]},
                {"date": "2026-12-17", "clients": [{"client": "codex", "modelId": "gpt-5.4",
                    "tokens": {"input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                        "reasoning": 0},
                    "cost": 0.1, "costProvenance": {"kind": "estimated"}}]}
            ]}))
            .unwrap()
        };
        // Usage without a date belongs to another model and does not matter here.
        let total = models(&[
            ("gpt-5.4", usage(50, 0.5, 0)),
            ("undated", usage(5, 0.0, 5)),
        ]);
        let today = verified_today(&graph(10), &total).unwrap();
        assert_eq!(today.pricing_totals(), (0.1, 0));
        assert_eq!(today.tool_totals()[Tool::Codex.index()], 10);
        assert!(verified_today(&graph(12), &total).is_none());
    }

    #[test]
    fn today_rows_group_by_the_shared_model_label() {
        let scan: Report = serde_json::from_value(serde_json::json!({
            "groupBy": SESSION_GROUP,
            "entries": [
                {"client": "codex", "sessionId": "a", "model": "gpt-5.4", "input": 3,
                 "output": 1, "cacheRead": 0, "cacheWrite": 0, "cost": 0.25},
                {"client": "codex", "sessionId": "b", "model": "gpt-5.4", "input": 5,
                 "output": 1, "cacheRead": 0, "cacheWrite": 0, "cost": 0.5},
                {"client": "claude", "sessionId": "c", "model": "claude-sonnet-4-6", "input": 2,
                 "output": 0, "cacheRead": 0, "cacheWrite": 0}
            ]
        }))
        .unwrap();
        let live = live_models(&scan, day()).unwrap();
        assert_eq!(row_of(&live, "gpt-5.4").tokens.total(), 10);
        assert_eq!(live.pricing_totals(), (0.75, 2));
    }
}
