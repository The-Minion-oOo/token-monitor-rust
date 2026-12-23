//! The items on the rail, their settings and what each card shows.

use crate::desktop_locale::Language;
use crate::desktop_look::rows::{choices, menu, note, switch_row};
use crate::usage::{ByTool, Session, Tool};
use crate::windows::{
    Period, RangeUsage, compact_tokens, currency, estimated_cost, format_tokens,
    limit_readings::{self, Choice, Provider, Quota},
    ordered_rows,
    sessions::cache_hit_label,
    surface_facts::{self, Facts},
};
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Color32, Ui};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::time::{Duration, Instant};

pub(super) const MAX_ITEMS: usize = 24;
/// A longer card would no longer fit a small work area at a readable size.
pub(super) const MAX_CARD_ROWS: usize = 12;
pub(super) const MAX_TOOL_ROWS: usize = 7;
const RUNNING_FOR: TimeDelta = TimeDelta::minutes(10);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum Item {
    Usage {
        period: Period,
        #[serde(default = "on")]
        show_cost: bool,
    },
    LiveRate {
        #[serde(default)]
        per_minute: bool,
    },
    Sessions {
        #[serde(default)]
        running_only: bool,
        #[serde(default)]
        by_tool: bool,
        #[serde(default)]
        detail: Detail,
    },
    CacheHit,
    Limits {
        provider: Provider,
        #[serde(default)]
        window: Choice,
        #[serde(default = "on")]
        show_usage: bool,
        #[serde(default = "on")]
        show_sessions: bool,
    },
}

/// The second line of the Sessions cell.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Detail {
    None,
    Rate,
    #[default]
    #[serde(other)]
    Tools,
}

fn on() -> bool {
    true
}

impl Item {
    /// The three rows of a dock whose items were never edited.
    pub(super) const TODAY: Self = Self::Usage {
        period: Period::Today,
        show_cost: false,
    };
    pub(super) const RECENT: Self = Self::Sessions {
        running_only: false,
        by_tool: false,
        detail: Detail::None,
    };
    pub(super) const QUOTA: Self = Self::Limits {
        provider: Provider::CODEX,
        window: Choice::Lowest,
        show_usage: false,
        show_sessions: false,
    };

    fn limits(provider: Provider) -> Self {
        Self::Limits {
            provider,
            window: Choice::Primary,
            show_usage: true,
            show_sessions: true,
        }
    }

    /// The same metric or provider, whatever its options are.
    fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Usage { period: a, .. }, Self::Usage { period: b, .. }) => a == b,
            (Self::Limits { provider: a, .. }, Self::Limits { provider: b, .. }) => a == b,
            (a, b) => std::mem::discriminant(&a) == std::mem::discriminant(&b),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Usage { period, .. } => period.label(),
            Self::LiveRate { .. } => "Live rate",
            Self::Sessions { .. } => "Sessions",
            Self::CacheHit => "Cache hit rate",
            Self::Limits { provider, .. } => provider.label(),
        }
    }

    fn rail_label(self) -> &'static str {
        match self {
            Self::Usage { period, .. } => match period {
                Period::Week => "Week",
                Period::Last7 => "7 days",
                Period::Last30 => "30 days",
                Period::Month => "Month",
                Period::AllTime => "Total",
                Period::Today | Period::Yesterday => period.label(),
            },
            Self::LiveRate { per_minute } => surface_facts::rate(None, per_minute).1,
            Self::CacheHit => "Cache",
            Self::Limits { provider, .. } => provider.short_label(),
            Self::Sessions { .. } => self.name(),
        }
    }

    pub(super) fn shows_rate(self) -> bool {
        matches!(
            self,
            Self::LiveRate { .. }
                | Self::Sessions {
                    detail: Detail::Rate,
                    ..
                }
        )
    }

    pub(super) fn is_limits(self, wanted: Provider) -> bool {
        matches!(self, Self::Limits { provider, .. } if provider == wanted)
    }

    fn options(&mut self, ui: &mut Ui) {
        match self {
            Self::Usage { show_cost, .. } => {
                note(ui, "The card breaks the total down by tool.");
                switch_row(ui, "Show cost on the rail", show_cost);
            }
            Self::LiveRate { per_minute } => {
                let units = [(false, "Tokens per second"), (true, "Tokens per minute")];
                choices(ui, "Rate", per_minute, &units);
                note(ui, "Uses the timing recorded with new replies.");
            }
            Self::Sessions {
                running_only,
                by_tool,
                detail,
            } => {
                note(ui, "Every tracked tool's sessions in one list.");
                switch_row(ui, "Only show running sessions", running_only);
                let layouts = [(false, "Single timeline"), (true, "Group by tool")];
                choices(ui, "List layout", by_tool, &layouts);
                let details = [
                    (Detail::None, "Sessions today"),
                    (Detail::Tools, "Working tools"),
                    (Detail::Rate, "Live token rate"),
                ];
                choices(ui, "Rail cell shows", detail, &details);
            }
            Self::CacheHit => note(ui, "Today's input tokens that came from the cache."),
            Self::Limits {
                provider,
                window,
                show_usage,
                show_sessions,
            } => {
                let current = Choice::ALL.iter().find(|(choice, _)| choice == window);
                let name = current.map_or("Automatic", |(_, name)| name);
                let names = Choice::ALL.iter().map(|(_, name)| *name);
                if let Some(index) = menu(ui, "Quota window", name, names) {
                    *window = Choice::ALL[index].0;
                }
                if provider.tool().is_some() {
                    switch_row(ui, "Show token usage in card", show_usage);
                    switch_row(ui, "Show recent sessions in card", show_sessions);
                }
            }
        }
    }
}

/// Leaves out repeated items and any past the limit.
pub(super) fn normalized(items: Vec<Item>) -> Vec<Item> {
    let mut kept: Vec<Item> = Vec::new();
    for item in items {
        if kept.len() < MAX_ITEMS && !kept.iter().any(|other| other.same(item)) {
            kept.push(item);
        }
    }
    kept
}

/// Returns the edited list, or `None` inside to go back to the first three rows.
pub(super) fn editor(
    ui: &mut Ui,
    items: &[Item],
    automatic: bool,
    quotas: &[Quota],
) -> Option<Option<Vec<Item>>> {
    let mut reset = false;
    let mut next = items.to_vec();
    ordered_rows::compose(
        ui,
        "dock-items",
        &mut next,
        |item| item.name(),
        |ui, item| item.options(ui),
    );
    note(
        ui,
        if items.is_empty() {
            "The dock is empty. Use Add item for limits or usage."
        } else {
            "Drag to reorder. Click an item to configure it."
        },
    );
    ui.horizontal(|ui| {
        let missing = |item: Item| !items.iter().any(|other| other.same(item));
        let groups = [
            (
                "Limits",
                limit_readings::offered(quotas, None)
                    .into_iter()
                    .map(Item::limits)
                    .filter(|item| missing(*item))
                    .collect::<Vec<_>>(),
            ),
            (
                "Usage",
                Period::HOME
                    .map(|period| Item::Usage {
                        period,
                        show_cost: true,
                    })
                    .into_iter()
                    .chain([Item::LiveRate { per_minute: false }, Item::CacheHit])
                    .filter(|item| missing(*item))
                    .collect(),
            ),
            (
                "Sessions",
                [Item::Sessions {
                    running_only: false,
                    by_tool: false,
                    detail: Detail::Tools,
                }]
                .into_iter()
                .filter(|item| missing(*item))
                .collect(),
            ),
        ];
        ui.add_enabled_ui(items.len() < MAX_ITEMS, |ui| {
            ui.menu_button("Add item", |ui| {
                if groups.iter().all(|(_, items)| items.is_empty()) {
                    ui.label("Everything available is already in the dock.");
                }
                for (name, items) in groups.iter().filter(|(_, items)| !items.is_empty()) {
                    ui.small(*name);
                    for item in items {
                        if ui.button(item.name()).clicked() {
                            next.push(*item);
                            ui.close();
                        }
                    }
                }
            })
        });
        reset = ui
            .add_enabled(!automatic, egui::Button::new("Reset"))
            .clicked();
    });
    if reset {
        Some(None)
    } else {
        (next != items).then_some(Some(next))
    }
}

/// One row of a card. `meter` is what remains and the share to fill.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub(super) text: String,
    pub(super) meter: Option<Meter>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Meter {
    pub(super) left: f64,
    pub(super) shown: f64,
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        Self { text, meter: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cell {
    pub(super) label: &'static str,
    pub(super) value: String,
    pub(super) detail: Option<String>,
    pub(super) meter: Option<Meter>,
    /// The provider's own colour for its meters.
    pub(super) color: Option<Color32>,
    /// What remains of the quota on the rail.
    pub(super) left: Option<f64>,
    pub(super) title: String,
    pub(super) hint: &'static str,
    pub(super) rows: Vec<Line>,
}

pub(super) struct Cells {
    pub(super) cells: Vec<Cell>,
    /// When a reading on the rail runs out.
    pub(super) next: Option<Instant>,
}

pub(super) struct Style {
    pub(super) currency: currency::Display,
    pub(super) show_used: bool,
    pub(super) palette: crate::windows::appearance::Palette,
    /// The rail was never edited, so it keeps its first look.
    pub(super) automatic: bool,
}

pub(super) fn cells(items: &[Item], facts: &Facts<'_>, style: &Style) -> Cells {
    let mut next = None;
    let now = Utc::now();
    let cells = items
        .iter()
        .map(|item| {
            let (cell, expiry) = item.cell(facts, style, now);
            next = [next, expiry].into_iter().flatten().min();
            cell
        })
        .collect();
    Cells { cells, next }
}

impl Item {
    fn cell(self, facts: &Facts<'_>, style: &Style, now: DateTime<Utc>) -> (Cell, Option<Instant>) {
        let mut cell = Cell {
            label: self.rail_label(),
            value: "—".into(),
            detail: None,
            meter: None,
            color: None,
            left: None,
            title: self.name().into(),
            hint: "Click to open Home",
            rows: Vec::new(),
        };
        let snapshot = facts.usage.snapshot;
        let mut expiry = None;
        match self {
            Self::Usage { period, show_cost } => {
                if period == Period::Today {
                    cell.title = "Today's usage".into();
                }
                let usage = facts.range(period);
                if let Some(totals) = usage.totals {
                    let total = totals.into_iter().sum::<u128>();
                    cell.value = compact_tokens(total);
                    cell.rows
                        .push(format!("{} tokens", format_tokens(total)).into());
                    cell.rows
                        .extend(tool_rows(totals).into_iter().map(Line::from));
                    cell.rows.extend(cost_row(&usage, style).map(Line::from));
                } else {
                    cell.rows.push("Usage unavailable".to_owned().into());
                }
                if show_cost {
                    cell.detail = Some(rail_cost(&usage, style));
                }
            }
            Self::LiveRate { per_minute } => {
                cell.value = surface_facts::rate(facts.rate, per_minute).0;
                let row = if let Some(reading) = facts.rate {
                    expiry = Some(reading.expires);
                    let [second, minute] =
                        [false, true].map(|per_minute| surface_facts::rate(facts.rate, per_minute));
                    cell.rows.push(format!("{} {}", second.0, second.1).into());
                    format!("{} {}", minute.0, minute.1)
                } else {
                    "Waiting for activity".into()
                };
                cell.rows.push(row.into());
            }
            Self::Sessions {
                running_only,
                by_tool,
                detail,
            } => {
                cell.title = "Recent sessions".into();
                cell.hint = "Click to open Session history";
                let Some(snapshot) = snapshot else {
                    cell.rows.push("Sessions unavailable".to_owned().into());
                    return (cell, None);
                };
                let running: Vec<_> = running(&snapshot.sessions, now).collect();
                if running_only || detail != Detail::None {
                    expiry = running.iter().filter_map(|(_, ends)| *ends).min();
                }
                let running: Vec<_> = running.into_iter().map(|(session, _)| session).collect();
                let shown = if running_only {
                    running.clone()
                } else {
                    snapshot.sessions.iter().collect()
                };
                let counted = if detail == Detail::None {
                    snapshot.sessions.len()
                } else {
                    running.len()
                };
                cell.value = counted.to_string();
                cell.detail = match detail {
                    Detail::None => None,
                    Detail::Tools => Some(working_tools(&running)),
                    Detail::Rate => {
                        let rate = facts.rate.map(|reading| reading.expires);
                        expiry = [expiry, rate].into_iter().flatten().min();
                        let (value, unit) = surface_facts::rate(facts.rate, false);
                        Some(format!("{value} {unit}"))
                    }
                };
                let limit = if style.automatic { 3 } else { 6 };
                cell.rows = session_rows(shown, limit, by_tool);
                if cell.rows.is_empty() {
                    let empty = if running_only {
                        "Nothing running right now"
                    } else {
                        "No sessions today"
                    };
                    cell.rows.push(empty.to_owned().into());
                }
            }
            Self::CacheHit => {
                cell.title = "Today's cache hit rate".into();
                let mut tokens = crate::usage::Tokens::default();
                let summed = snapshot.is_some_and(|snapshot| {
                    snapshot.tools.values().all(|row| tokens.add(*row).is_ok())
                });
                if let Some(rate) = cache_hit_label(tokens).filter(|_| summed) {
                    cell.value = rate;
                    let input = u128::from(tokens.input) + u128::from(tokens.cache_write);
                    for (name, count) in [("Hit", tokens.cache_read.into()), ("Miss", input)] {
                        let row = format!("{name} · {} tokens", format_tokens(count));
                        cell.rows.push(row.into());
                    }
                } else {
                    cell.rows.push("No cache data today".to_owned().into());
                }
            }
            Self::Limits {
                provider,
                window,
                show_usage,
                show_sessions,
            } => {
                cell.title = format!("{} limits", provider.label());
                cell.color = Some(provider.color(style.palette));
                if style.automatic {
                    cell.label = "Quota";
                } else {
                    cell.value = "--".into();
                }
                if let Some(quota) = limit_readings::find(facts.quotas, provider) {
                    let wait = (quota.until - now).to_std().unwrap_or_default();
                    expiry = Some(Instant::now() + wait);
                    if let Some(window) = quota.headline(window) {
                        cell.value = window.value(style.show_used);
                        cell.left = window.left();
                        cell.meter = meter(window, style).filter(|_| !style.automatic);
                    }
                    let rows = quota.windows.iter().take(5).map(|window| Line {
                        text: window.row(style.show_used),
                        meter: meter(window, style),
                    });
                    cell.rows.extend(rows);
                } else {
                    let empty = if provider == Provider::CODEX {
                        "No recent local quota reading"
                    } else {
                        "No recent reading"
                    };
                    cell.rows.push(empty.to_owned().into());
                }
                let Some(tool) = provider.tool() else {
                    return (cell, expiry);
                };
                if show_sessions && let Some(snapshot) = snapshot {
                    let own = snapshot.sessions.iter().filter(|row| row.tool == tool);
                    cell.rows.extend(session_rows(own.collect(), 3, false));
                }
                if show_usage {
                    for period in [Period::Today, Period::Month] {
                        cell.rows
                            .extend(tool_usage(facts, period, tool, style).map(Line::from));
                    }
                }
            }
        }
        cell.rows.truncate(MAX_CARD_ROWS);
        (cell, expiry)
    }
}

fn meter(window: &limit_readings::Window, style: &Style) -> Option<Meter> {
    let left = window.left()?;
    let shown = if style.show_used { 100.0 - left } else { left };
    Some(Meter { left, shown })
}

/// Sessions used within the last ten minutes and when each one stops counting.
fn running(
    sessions: &[Session],
    now: DateTime<Utc>,
) -> impl Iterator<Item = (&Session, Option<Instant>)> {
    sessions.iter().filter_map(move |session| {
        let at = DateTime::from_timestamp_millis(session.last_active_ms?)?;
        let left = (at + RUNNING_FOR - now).to_std().ok()?;
        let ends = left + Duration::from_millis(1);
        (at <= now).then(|| (session, Instant::now().checked_add(ends)))
    })
}

fn working_tools(running: &[&Session]) -> String {
    let mut tools: Vec<_> = running.iter().map(|session| session.tool).collect();
    tools.sort_unstable();
    tools.dedup();
    match tools[..] {
        [] => "Idle".into(),
        [tool] => short_name(tool).into(),
        [first, ..] => format!("{} +{}", short_name(first), tools.len() - 1),
    }
}

fn short_name(tool: Tool) -> &'static str {
    tool.name().split(' ').next().unwrap_or_default()
}

fn session_rows(mut sessions: Vec<&Session>, limit: usize, by_tool: bool) -> Vec<Line> {
    sessions.truncate(limit);
    if by_tool {
        sessions.sort_by_key(|session| (session.tool, Reverse(session.last_active_ms)));
    }
    let mut heading = None;
    let mut rows = Vec::new();
    for session in sessions {
        let time = session
            .last_active_ms
            .and_then(DateTime::from_timestamp_millis)
            .map(|time| format!("{} · ", time.with_timezone(&Local).format("%H:%M")))
            .unwrap_or_default();
        let tokens = format!("{} tokens", format_tokens(session.total()));
        if by_tool {
            if heading.replace(session.tool) != Some(session.tool) {
                rows.push(session.tool.name().to_owned().into());
            }
            rows.push(format!("    {time}{tokens}").into());
        } else {
            rows.push(format!("{time}{} · {tokens}", session.tool.name()).into());
        }
    }
    rows
}

fn cost_row(usage: &RangeUsage<'_>, style: &Style) -> Option<String> {
    let total = usage.totals?.into_iter().sum::<u128>();
    let (label, _, unpriced) = estimated_cost(usage.pricing?, style.currency, Language::English);
    Some(if unpriced > 0 && unpriced < total {
        format!("{label} (partial)")
    } else {
        label
    })
}

fn rail_cost(usage: &RangeUsage<'_>, style: &Style) -> String {
    usage
        .pricing
        .map(|report| report.pricing_totals())
        .filter(|(_, unpriced)| *unpriced == 0)
        .map_or_else(|| "—".into(), |(cost, _)| style.currency.short_cost(cost))
}

fn tool_usage(facts: &Facts<'_>, period: Period, tool: Tool, style: &Style) -> Option<String> {
    let usage = facts.range(period);
    let tokens = usage.totals?[tool.index()];
    let mut row = format!("{} · {} tokens", period.label(), format_tokens(tokens));
    let price = usage.pricing.and_then(|report| report.tools.get(&tool));
    if let Some(price) = price.filter(|price| u128::from(price.unpriced_tokens) < tokens) {
        let cost = style
            .currency
            .dashboard_cost(Language::English, price.cost_usd);
        row.push_str(&format!(" · {cost}"));
    }
    Some(row)
}

pub(super) fn tool_rows(counts: ByTool<u128>) -> Vec<String> {
    let mut tools: Vec<_> = Tool::ALL
        .into_iter()
        .zip(counts)
        .filter(|&(tool, count)| tool.is_core() || count > 0)
        .collect();
    if tools.len() > MAX_TOOL_ROWS {
        tools.retain(|&(_, count)| count > 0);
    }
    let mut rest = Vec::new();
    if tools.len() > MAX_TOOL_ROWS {
        tools.sort_by_key(|&(_, count)| Reverse(count));
        rest = tools.split_off(MAX_TOOL_ROWS - 1);
    }
    let mut rows: Vec<_> = tools
        .into_iter()
        .map(|(tool, count)| format!("{} · {} tokens", tool.name(), format_tokens(count)))
        .collect();
    if !rest.is_empty() {
        let total: u128 = rest.iter().map(|(_, count)| count).sum();
        rows.push(format!(
            "{} other tools · {} tokens",
            rest.len(),
            format_tokens(total)
        ));
    }
    rows
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::usage::{ModelReport, ModelUsage, Snapshot, Tokens};
    use crate::windows::limit_readings::{Window, tests::quota};
    use crate::windows::{UsageView, appearance::Palette, export::Freshness};

    pub(in crate::windows) fn session(tool: Tool, minutes: i64, input: u64) -> Session {
        serde_json::from_value(serde_json::json!({
            "tool": tool,
            "id": format!("fixture-{minutes}"),
            "last_active_ms": (Utc::now() - TimeDelta::minutes(minutes)).timestamp_millis(),
            "tokens": {"input": input, "output": 0, "cache_read": 0, "cache_write": 0, "reasoning": 0},
            "models": {},
        }))
        .unwrap()
    }

    /// Generated usage: 400 tokens today and $12.34 in total.
    pub(in crate::windows) fn with_facts<T>(
        rate: Option<crate::live_rate::Reading>,
        read: impl FnOnce(&Facts<'_>) -> T,
    ) -> T {
        let today = Local::now().date_naive();
        let tokens = |input, cache_read| Tokens {
            input,
            cache_read,
            ..Tokens::default()
        };
        let snapshot = Snapshot {
            day: today,
            total: 400,
            tools: [
                (Tool::Codex, tokens(40, 100)),
                (Tool::Claude, tokens(60, 200)),
            ]
            .into(),
            sessions: vec![
                session(Tool::Claude, 1, 60),
                session(Tool::Codex, 4, 40),
                session(Tool::Claude, 300, 300),
            ],
        };
        let price = |input, cost_usd| ModelUsage {
            tokens: tokens(input, 0),
            cost_usd,
            unpriced_tokens: 0,
        };
        let lifetime = ModelReport {
            day: today,
            tools: [
                (Tool::Codex, price(1_000_000, 10.0)),
                (Tool::Claude, price(240_000, 2.34)),
            ]
            .into(),
            models: Default::default(),
            timing: None,
        };
        let quotas = [
            quota(
                Provider::CODEX,
                vec![
                    Window::timed(300, 36.0, Some(Utc::now() + TimeDelta::hours(3))),
                    Window::timed(10080, 91.0, None),
                ],
            ),
            quota(
                Provider::CLAUDE,
                vec![
                    Window::timed(300, 22.0, None),
                    Window::timed(10080, 43.0, None),
                ],
            ),
        ];
        read(&Facts {
            usage: UsageView {
                today,
                snapshot: Some(&snapshot),
                history: None,
                recent: None,
                lifetime: Some(&lifetime),
            },
            fresh: Freshness {
                snapshot: true,
                history: true,
                recent: true,
                lifetime: true,
            },
            retained_days: &[],
            quotas: &quotas,
            rate,
        })
    }

    pub(in crate::windows) fn style(show_used: bool, automatic: bool) -> Style {
        let root = tempfile::tempdir().unwrap();
        Style {
            currency: currency::Settings::open(root.path()).display(),
            show_used,
            palette: Palette::for_dark(true),
            automatic,
        }
    }

    /// One of each item with its first options.
    pub(in crate::windows) fn every_item() -> Vec<Item> {
        let periods = Period::HOME.map(|period| Item::Usage {
            period,
            show_cost: true,
        });
        [Provider::CODEX, Provider::CLAUDE]
            .map(Item::limits)
            .into_iter()
            .chain(periods)
            .chain([
                Item::LiveRate { per_minute: false },
                Item::Sessions {
                    running_only: false,
                    by_tool: true,
                    detail: Detail::Tools,
                },
                Item::CacheHit,
            ])
            .collect()
    }

    fn read(item: Item, show_used: bool, automatic: bool) -> (Cell, Option<Instant>) {
        with_facts(None, |facts| {
            item.cell(facts, &style(show_used, automatic), Utc::now())
        })
    }

    fn texts(cell: &Cell) -> Vec<&str> {
        cell.rows.iter().map(|row| row.text.as_str()).collect()
    }

    #[test]
    fn the_first_three_rows_keep_their_labels_values_and_cards() {
        let row = |item| read(item, false, true).0;
        let today = row(Item::TODAY);
        assert_eq!((today.label, today.value.as_str()), ("Today", "400"));
        assert_eq!(today.title, "Today's usage");
        assert_eq!(
            texts(&today),
            [
                "400 tokens",
                "Codex · 140 tokens",
                "Claude Code · 260 tokens"
            ]
        );
        let sessions = row(Item::RECENT);
        assert_eq!((sessions.label, sessions.value.as_str()), ("Sessions", "3"));
        assert_eq!(sessions.rows.len(), 3);
        let quota = row(Item::QUOTA);
        assert_eq!((quota.label, quota.value.as_str()), ("Quota", "9%"));
        assert!(texts(&quota)[0].starts_with("5h 64% left · resets "));
        assert_eq!(texts(&quota)[1], "7d 9% left");
        for cell in [today, sessions, quota] {
            assert_eq!((cell.detail, cell.meter), (None, None));
        }
    }

    #[test]
    fn limits_follow_used_and_remaining_and_colours_follow_what_is_left() {
        for (show_used, value, first, shown) in [
            (false, "64%", "5h 64% left", 64.0),
            (true, "36%", "5h 36% used", 36.0),
        ] {
            let (cell, expiry) = read(Item::limits(Provider::CODEX), show_used, false);
            assert_eq!((cell.label, cell.value.as_str()), ("Codex", value));
            assert!(texts(&cell)[0].starts_with(first));
            assert_eq!(cell.meter, Some(Meter { left: 64.0, shown }));
            assert_eq!(cell.left, Some(64.0));
            assert!(expiry.is_some());
            assert!(texts(&cell).contains(&"Today · 140 tokens"));
            assert_eq!(cell.rows.len(), 4);
        }
        let missing = Provider::find("deepseek").unwrap();
        let (cell, expiry) = read(Item::limits(missing), false, false);
        assert_eq!(cell.value, "--");
        assert_eq!((texts(&cell), expiry), (vec!["No recent reading"], None));
    }

    #[test]
    fn each_metric_reads_the_apps_own_reports() {
        let cell = |item| read(item, false, false).0;
        let total = cell(Item::Usage {
            period: Period::AllTime,
            show_cost: true,
        });
        assert_eq!((total.label, total.value.as_str()), ("Total", "1.2M"));
        assert_eq!(total.detail.as_deref(), Some("$12.3"));
        assert_eq!(texts(&total).last(), Some(&"$12.34"));
        let month = cell(Item::Usage {
            period: Period::Month,
            show_cost: true,
        });
        assert_eq!(
            (month.value.as_str(), month.detail.as_deref()),
            ("—", Some("—"))
        );
        let cache = cell(Item::CacheHit);
        assert_eq!(cache.value, "75%");
        assert_eq!(texts(&cache), ["Hit · 300 tokens", "Miss · 100 tokens"]);

        let sessions = |running_only, by_tool, detail| {
            let item = Item::Sessions {
                running_only,
                by_tool,
                detail,
            };
            read(item, false, false)
        };
        let (running, expiry) = sessions(true, false, Detail::Tools);
        assert_eq!(running.value, "2");
        assert_eq!(running.detail.as_deref(), Some("Codex +1"));
        assert_eq!(running.rows.len(), 2);
        assert!(expiry.unwrap() <= Instant::now() + Duration::from_secs(361));
        let (grouped, _) = sessions(false, true, Detail::Rate);
        assert_eq!(grouped.detail.as_deref(), Some("— tok/s"));
        assert_eq!(grouped.rows.len(), 5);
        assert_eq!(texts(&grouped)[0], "Codex");

        let idle = cell(Item::LiveRate { per_minute: false });
        assert_eq!((idle.label, idle.value.as_str()), ("tok/s", "—"));
        let reading = crate::live_rate::Reading {
            tokens_per_second: 42.5,
            tokens_per_minute: 12_345.0,
            expires: Instant::now() + Duration::from_secs(8),
        };
        let (active, expiry) = with_facts(Some(reading), |facts| {
            Item::LiveRate { per_minute: true }.cell(facts, &style(false, false), Utc::now())
        });
        assert_eq!((active.label, active.value.as_str()), ("TPM", "12.3K"));
        assert_eq!(texts(&active), ["42.5 tok/s", "12.3K TPM"]);
        assert_eq!(expiry, Some(reading.expires));
    }

    #[test]
    fn saved_items_drop_what_this_version_does_not_know() {
        let read = |items: serde_json::Value| {
            let value = serde_json::json!({"enabled": true, "items": items});
            serde_json::from_value::<super::super::Layout>(value).unwrap()
        };
        let layout = read(serde_json::json!([
            {"type": "hologram"},
            {"type": "usage", "period": "nextWeek"},
            {"type": "usage", "period": "week"},
            {"type": "limits", "provider": "from-2030"},
            {"type": "limits", "provider": "claude", "window": "fortnight", "glow": 3},
            {"type": "sessions", "detail": "poem"},
            {"type": "limits", "provider": "claude", "window": "weekly"},
            7,
        ]));
        let sessions = Item::Sessions {
            running_only: false,
            by_tool: false,
            detail: Detail::Tools,
        };
        let expected = [
            Item::Usage {
                period: Period::Week,
                show_cost: true,
            },
            Item::limits(Provider::CLAUDE),
            sessions,
        ];
        assert_eq!(layout.items(), expected);
        assert!(layout.enabled);
        assert_eq!(read(serde_json::json!([])).items(), []);
        for damaged in [serde_json::json!(null), serde_json::json!("usage")] {
            assert_eq!(
                read(damaged).items(),
                [Item::TODAY, Item::RECENT, Item::QUOTA]
            );
        }
        let every = every_item();
        let saved = serde_json::to_value(&every).unwrap();
        assert_eq!(read(saved).items(), every);
        let repeated = vec![Item::CacheHit; 30];
        assert_eq!(normalized(repeated), [Item::CacheHit]);
    }

    #[test]
    fn the_composer_adds_moves_configures_removes_and_resets_items() {
        use crate::desktop_look::rows::drawn;
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut items = vec![Item::TODAY, Item::RECENT, Item::QUOTA];
        let mut automatic = true;
        let frame = |items: &mut Vec<Item>, automatic: &mut bool, events| {
            let input = egui::RawInput {
                events,
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700.0, 900.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                if let Some(edited) = editor(ui, items, *automatic, &[]) {
                    *automatic = edited.is_none();
                    *items = edited.unwrap_or_else(|| vec![Item::TODAY, Item::RECENT, Item::QUOTA]);
                }
            });
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let act = |items: &mut Vec<Item>, automatic: &mut bool, label: &str, action| {
            let tree = frame(items, automatic, vec![]);
            let found = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label));
            let target_node = found.unwrap_or_else(|| panic!("no {label}")).0;
            let request = ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            };
            frame(
                items,
                automatic,
                vec![egui::Event::AccessKitActionRequest(request)],
            );
        };
        let click = |items: &mut Vec<Item>, automatic: &mut bool, label: &str| {
            act(items, automatic, label, Action::Click);
        };
        click(&mut items, &mut automatic, "Add item");
        click(&mut items, &mut automatic, "Claude Code");
        assert!(!automatic);
        assert_eq!(items[3], Item::limits(Provider::CLAUDE));
        click(&mut items, &mut automatic, "Remove Sessions");
        assert_eq!(items.len(), 3);
        click(&mut items, &mut automatic, "Today");
        click(&mut items, &mut automatic, "Show cost on the rail");
        assert_eq!(
            items[0],
            Item::Usage {
                period: Period::Today,
                show_cost: true
            }
        );
        act(&mut items, &mut automatic, "Reorder Today", Action::Focus);
        let down = egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        // A grip locks the arrow keys one frame after it gets the focus.
        frame(&mut items, &mut automatic, vec![]);
        frame(&mut items, &mut automatic, vec![down.clone()]);
        assert_eq!(items[1].name(), "Today");
        frame(&mut items, &mut automatic, vec![]);
        frame(&mut items, &mut automatic, vec![down]);
        assert_eq!(items[2].name(), "Today");
        act(&mut items, &mut automatic, "Reset", Action::Click);
        assert!(automatic);
        assert_eq!(items, [Item::TODAY, Item::RECENT, Item::QUOTA]);

        let labels = drawn(|ui| {
            assert_eq!(editor(ui, &[], false, &[]), None);
        });
        assert!(
            labels
                .keys()
                .any(|label| label.starts_with("The dock is empty"))
        );
    }

    #[test]
    fn dragging_a_grip_drops_the_item_where_it_is_released() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut items = every_item();
        let frame = |items: &mut Vec<Item>, events| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700.0, 900.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                if let Some(Some(edited)) = editor(ui, items, false, &[]) {
                    *items = edited;
                }
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let center = |label: &str| {
                let found = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(label));
                let bounds = found.unwrap().1.bounds().unwrap();
                egui::pos2(
                    (bounds.x0 + bounds.x1) as f32 / 2.0,
                    (bounds.y0 + bounds.y1) as f32 / 2.0,
                )
            };
            (center("Reorder Codex"), center("Reorder Yesterday"))
        };
        let (from, to) = frame(&mut items, vec![]);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut items,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        let to = to + egui::vec2(0.0, 3.0);
        frame(&mut items, vec![egui::Event::PointerMoved(to)]);
        frame(&mut items, vec![button(to, false)]);
        let names: Vec<_> = items.iter().take(5).map(|item| item.name()).collect();
        assert_eq!(
            names,
            ["Claude Code", "Today", "Yesterday", "Codex", "This Week"]
        );
    }

    #[test]
    fn today_lists_every_tool_until_the_smallest_share_one_row() {
        let mut counts = crate::usage::core_counts(140, 260);
        for extra in 0..=Tool::ALL.len() - 2 {
            if extra > 0 {
                counts[extra + 1] = extra as u64;
            }
            let rows = tool_rows(counts.map(u128::from));
            assert_eq!(rows.len(), (extra + 2).min(MAX_TOOL_ROWS));
            if extra + 2 <= MAX_TOOL_ROWS {
                assert_eq!(
                    rows[..2],
                    ["Codex · 140 tokens", "Claude Code · 260 tokens"]
                );
                assert!(!rows.iter().any(|row| row.contains("other tools")));
            } else {
                assert_eq!(rows[0], "Claude Code · 260 tokens");
                let hidden = extra as u64 - 4;
                assert_eq!(
                    rows[MAX_TOOL_ROWS - 1],
                    format!(
                        "{hidden} other tools · {} tokens",
                        format_tokens(hidden * (hidden + 1) / 2)
                    )
                );
            }
        }
    }
}
