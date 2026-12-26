//! The items on the rail, their settings and what each card shows.

use crate::desktop_locale::{Language, Text};
use crate::desktop_look::rows::{choices, note, switch_row};
use crate::desktop_ui::Compact;
use crate::usage::{ByTool, Session, Tool};
use crate::windows::{
    Period, RangeUsage,
    composition::{pick, provider_mark},
    currency, estimated_cost,
    limit_history::Chart,
    limit_readings::{self, Choice, Provider, Quota},
    limit_settings, ordered_rows,
    sessions::cache_hit_label,
    surface_facts::{self, Facts, period_name},
};
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::fmt::Display;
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
    /// A button that does the same as Refresh in the window.
    Refresh,
    Limits {
        provider: Provider,
        #[serde(default)]
        window: Choice,
        #[serde(default)]
        account: Headline,
        #[serde(default = "on")]
        show_usage: bool,
        #[serde(default = "on")]
        show_sessions: bool,
    },
}

/// Whose quota the rail shows. Only Codex has a current account, so every other provider
/// begins with the one that has the least left.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Headline {
    Lowest,
    One(u64),
    #[default]
    #[serde(other)]
    Active,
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
    /// The three rows of a dock from before new ones began with the connected limits.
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
        account: Headline::Active,
        show_usage: false,
        show_sessions: false,
    };

    pub(super) fn limits(provider: Provider) -> Self {
        Self::Limits {
            provider,
            window: Choice::Primary,
            account: Headline::Active,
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
            Self::Usage { period, .. } => match period {
                Period::AllTime => "Total",
                period => period_name(period),
            },
            Self::LiveRate { .. } => "Live rate",
            Self::Sessions { .. } => "Sessions",
            Self::CacheHit => "Cache hit rate",
            Self::Refresh => "Refresh",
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
            Self::LiveRate { per_minute } => surface_facts::rate_unit(per_minute),
            Self::CacheHit => "Cache",
            Self::Limits { provider, .. } => provider.short_label(),
            Self::Sessions { .. } | Self::Refresh => self.name(),
        }
    }

    /// Its mark in Settings and on the rail.
    fn glyph(self) -> &'static str {
        match self {
            Self::Usage { period, .. } => match period {
                Period::Today => "TODAY",
                Period::Yesterday => "YDAY",
                Period::Week => "WEEK",
                Period::Last7 => "7D",
                Period::Last30 => "30D",
                Period::Month => "MONTH",
                Period::AllTime => "TOTAL",
            },
            Self::LiveRate { .. } => "RATE",
            Self::Sessions { .. } => "SESSIONS",
            Self::CacheHit => "CACHE",
            Self::Refresh => "REFRESH",
            Self::Limits { provider, .. } => provider.short_label(),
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

    fn options(&mut self, ui: &mut Ui, quotas: &[Quota], hidden: &mut Vec<u64>) {
        match self {
            Self::Usage { show_cost, .. } => {
                note(
                    ui,
                    "Tokens with their cost beneath, across tracked tools. The card breaks it down by tool.",
                );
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
                note(ui, "Every tracked tool’s sessions in one list.");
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
            Self::Refresh => note(ui, "Refreshes usage and limits without opening the app."),
            Self::Limits {
                provider,
                window,
                account,
                show_usage,
                show_sessions,
            } => {
                if provider.tool().is_some() {
                    switch_row(ui, "Show token usage in card", show_usage);
                    switch_row(ui, "Show recent sessions in card", show_sessions);
                }
                pick(ui, "Quota window", window, &Choice::ALL);
                let own: Vec<_> = quotas
                    .iter()
                    .filter(|quota| quota.provider == *provider)
                    .map(|quota| &quota.owner)
                    .collect();
                let one = match *account {
                    Headline::One(id) => id,
                    _ => own.first().map_or(0, |owner| owner.id),
                };
                let codex = *provider == Provider::CODEX;
                let mut accounts = vec![(Headline::Lowest, "Lowest remaining")];
                if codex {
                    accounts.insert(0, (Headline::Active, "Current account"));
                } else if *account == Headline::Active {
                    *account = Headline::Lowest;
                }
                if own.len() > 1 || matches!(account, Headline::One(_)) {
                    accounts.push((Headline::One(one), "Specific account"));
                }
                if accounts.len() > 1 {
                    choices(ui, "Rail value", account, &accounts);
                }
                if let Headline::One(id) = account {
                    limit_readings::account_menu(ui, id, &own);
                }
                if own.len() > 1 || own.iter().any(|owner| hidden.contains(&owner.id)) {
                    note(ui, "Accounts shown");
                    let names = limit_readings::account_names(ui, &own);
                    for (owner, name) in own.iter().zip(&names) {
                        let mut on = !hidden.contains(&owner.id);
                        if switch_row(ui, name, &mut on) {
                            hidden.retain(|id| *id != owner.id);
                            if !on {
                                hidden.push(owner.id);
                            }
                        }
                    }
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

/// Returns the edited list, or `None` inside to go back to the rows of a new dock.
pub(super) fn editor(
    ui: &mut Ui,
    items: &[Item],
    automatic: bool,
    quotas: &[Quota],
    hidden: &mut Vec<u64>,
) -> Option<Option<Vec<Item>>> {
    let mut next = items.to_vec();
    let marks = items.iter().map(|item| match item {
        Item::Limits { provider, .. } => provider_mark(ui, *provider),
        item => Some(ordered_rows::Mark::Text(item.glyph())),
    });
    let composer = ordered_rows::Composer {
        salt: "dock-items",
        title: "Items",
        hint: "Drag to reorder · click to configure",
        empty: "The dock is empty. Use + to add limits or usage.",
        add: "Add item",
        reset: !automatic,
        down: true,
        limit: MAX_ITEMS,
        marks: marks.map_while(|mark| mark).collect(),
    };
    let reset = composer.show(
        ui,
        &mut next,
        |item| item.name(),
        |ui, item| item.options(ui, quotas, hidden),
        |ui| {
            let missing = |choices: Vec<Item>| -> Vec<_> {
                let missing = |item: &Item| !items.iter().any(|other| other.same(*item));
                let choices = choices.into_iter().filter(missing);
                choices.map(|item| (item, item.name())).collect()
            };
            let limits = limit_readings::offered(quotas, None).into_iter();
            let usage = Period::HOME.map(|period| Item::Usage {
                period,
                show_cost: true,
            });
            let rates = [Item::LiveRate { per_minute: false }, Item::CacheHit];
            let sessions = Item::Sessions {
                running_only: false,
                by_tool: false,
                detail: Detail::Tools,
            };
            let groups = [
                ("Limits", missing(limits.map(Item::limits).collect())),
                ("Usage", missing(usage.into_iter().chain(rates).collect())),
                ("Sessions", missing(vec![sessions])),
                ("Actions", missing(vec![Item::Refresh])),
            ];
            if groups.iter().all(|(_, items)| items.is_empty()) {
                note(ui, "Everything available is already in the dock.");
            }
            ordered_rows::additions(ui, 1, &groups)
        },
    );
    if reset {
        Some(None)
    } else {
        (next != items).then_some(Some(next))
    }
}

/// One row of a card. `meter` is what remains and the share to fill.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    /// Whose logo is in front of the text.
    pub(super) tool: Option<Tool>,
    pub(super) text: String,
    pub(super) meter: Option<Meter>,
    /// What the row shows when it opens.
    pub(super) history: Option<Chart>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Meter {
    pub(super) left: f64,
    pub(super) shown: f64,
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        Self {
            tool: None,
            text,
            meter: None,
            history: None,
        }
    }
}

impl Line {
    fn of(tool: Tool, text: String) -> Self {
        Self {
            tool: Some(tool),
            ..text.into()
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cell {
    /// The name in the replays. It stays English.
    pub(super) label: &'static str,
    /// What the rail writes above the value.
    pub(super) caption: &'static str,
    pub(super) value: String,
    pub(super) detail: Option<String>,
    /// The tools at work, whose logos are below the value. The first one was used last.
    pub(super) working: Option<Vec<Tool>>,
    /// Whose quota it is. Its mark sits in a ring in place of the label.
    pub(super) provider: Option<Provider>,
    /// What remains of the quota on the rail.
    pub(super) left: Option<f64>,
    /// A session of this provider's tool was used within the last ten minutes.
    pub(super) running: bool,
    /// The quota is an old one of another computer, so it warns of nothing.
    pub(super) stale: bool,
    /// It has the picture of a button in place of a value.
    pub(super) button: bool,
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
    /// The rail was never edited, so its cards keep their first look.
    pub(super) automatic: bool,
    pub(super) history: bool,
    /// The reset forecast for Codex, while it is on.
    pub(super) forecast: Option<String>,
    /// The ring of a tool at work turns.
    pub(super) running: bool,
    pub(super) mask_emails: bool,
    /// The accounts that the dock leaves out.
    pub(super) hidden: Vec<u64>,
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
        let language = facts.compact.language;
        let mut cell = Cell {
            label: self.rail_label(),
            caption: match self {
                Self::LiveRate { .. } => self.rail_label(),
                _ => language.phrase(self.glyph()),
            },
            value: "—".into(),
            detail: None,
            working: None,
            provider: None,
            left: None,
            running: false,
            stale: false,
            button: false,
            title: language.phrase(self.name()).into(),
            hint: language.phrase("Click to open Home"),
            rows: Vec::new(),
        };
        let snapshot = facts.usage.snapshot;
        let mut expiry = None;
        match self {
            Self::Usage { period, show_cost } => {
                if period == Period::Today {
                    cell.title = language.phrase("Today's usage").into();
                }
                let usage = facts.range(period);
                if let Some(totals) = usage.totals {
                    let total = totals.into_iter().sum::<u128>();
                    cell.value = facts.compact.tray_count(total);
                    cell.rows.push(tokens(language, total).into());
                    cell.rows.extend(tool_rows(language, totals));
                    cell.rows
                        .extend(cost_row(language, &usage, style).map(Line::from));
                } else {
                    let text = language.text(Text::UsageUnavailable);
                    cell.rows.push(text.to_owned().into());
                }
                if show_cost {
                    cell.detail = Some(rail_cost(&usage, style, facts.compact));
                }
            }
            Self::LiveRate { per_minute } => {
                cell.value = facts.rate_text(per_minute).0;
                let row = if let Some(reading) = facts.rate {
                    expiry = Some(reading.expires);
                    let [second, minute] =
                        [false, true].map(|per_minute| facts.rate_text(per_minute));
                    cell.rows.push(format!("{} {}", second.0, second.1).into());
                    format!("{} {}", minute.0, minute.1)
                } else {
                    language.phrase("Waiting for activity").into()
                };
                cell.rows.push(row.into());
            }
            Self::Sessions {
                running_only,
                by_tool,
                detail,
            } => {
                cell.title = language.phrase("Recent sessions").into();
                cell.hint = language.phrase("Click to open Session history");
                let Some(snapshot) = snapshot else {
                    let text = language.phrase("Sessions unavailable");
                    cell.rows.push(text.to_owned().into());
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
                match detail {
                    Detail::None => (),
                    Detail::Tools => cell.working = Some(working_tools(&running)),
                    Detail::Rate => {
                        let rate = facts.rate.map(|reading| reading.expires);
                        expiry = [expiry, rate].into_iter().flatten().min();
                        let (value, unit) = facts.rate_text(false);
                        cell.detail = Some(format!("{value} {unit}"));
                    }
                }
                let limit = if style.automatic { 3 } else { 6 };
                cell.rows = session_rows(language, shown, limit, by_tool);
                if cell.rows.is_empty() {
                    let empty = if running_only {
                        "Nothing running right now"
                    } else {
                        "No sessions today"
                    };
                    cell.rows.push(language.phrase(empty).to_owned().into());
                }
            }
            Self::CacheHit => {
                cell.title = language.phrase("Today's cache hit rate").into();
                let mut read = crate::usage::Tokens::default();
                let summed = snapshot.is_some_and(|snapshot| {
                    snapshot.tools.values().all(|row| read.add(*row).is_ok())
                });
                if let Some(rate) = cache_hit_label(read).filter(|_| summed) {
                    cell.value = rate;
                    let input = u128::from(read.input) + u128::from(read.cache_write);
                    for (name, count) in [("Hit", read.cache_read.into()), ("Miss", input)] {
                        let row =
                            format!("{} · {}", language.phrase(name), tokens(language, count));
                        cell.rows.push(row.into());
                    }
                } else {
                    let text = language.phrase("No cache data today");
                    cell.rows.push(text.to_owned().into());
                }
            }
            Self::Refresh => {
                cell.title = language.phrase("Refresh usage and limits").into();
                cell.hint = language.phrase("Click to refresh");
                cell.button = true;
                cell.value = language.phrase("Refresh Now").into();
            }
            Self::Limits {
                provider,
                window,
                account,
                show_usage,
                show_sessions,
            } => {
                cell.title = language.fill("{provider} limits", &[("provider", &provider.label())]);
                cell.provider = Some(provider);
                cell.value = "--".into();
                if style.automatic {
                    cell.label = "Quota";
                }
                let own = |quota: &&Quota| {
                    quota.provider == provider && !style.hidden.contains(&quota.owner.id)
                };
                let own = facts.quotas.iter().filter(own);
                let accounts = own.clone().count();
                let current = provider == Provider::CODEX && account == Headline::Active;
                let lowest = limit_readings::lowest_account(own.clone(), Some(provider), window);
                let shown = match account {
                    Headline::One(id) => own.clone().find(|quota| quota.owner.id == id),
                    _ => lowest.map(|(quota, _)| quota).filter(|_| !current),
                };
                if let Some(quota) = shown.or_else(|| limit_readings::find(own.clone(), provider)) {
                    // Another account can be the lowest after any of them changes.
                    let until = own
                        .clone()
                        .map(|quota| quota.until)
                        .min()
                        .unwrap_or(quota.until);
                    let wait = (until - now).to_std().unwrap_or_default();
                    expiry = Some(Instant::now() + wait);
                    if let Some(window) = quota.headline(window) {
                        cell.value = window.value(language, style.show_used);
                        cell.left = window.left();
                    }
                    if quota.stale {
                        cell.stale = true;
                        let account = quota.accounts.first();
                        let device =
                            account.and_then(|account| account.origin.as_ref()?.device.as_deref());
                        let parts = [language.phrase("Stale")].into_iter().chain(device);
                        cell.rows.push(parts.collect::<Vec<_>>().join(" · ").into());
                    }
                    let name = |quota: &Quota| {
                        let index = own.clone().position(|other| other == quota);
                        let index = index.unwrap_or(0);
                        quota.owner.label(language, index, style.mask_emails)
                    };
                    if accounts > 1 {
                        let label = match account {
                            Headline::One(_) => name(quota),
                            _ if current => language.phrase("Current account").into(),
                            _ => {
                                language.fill("Lowest of {count} accounts", &[("count", &accounts)])
                            }
                        };
                        cell.rows.push(label.into());
                    }
                    let rows = |quota: &Quota, most| -> Vec<Line> {
                        let line = |window: &limit_readings::Window| Line {
                            tool: None,
                            text: window.row(language, style.show_used),
                            meter: meter(window, style),
                            history: Chart::new(quota, window, now).filter(|_| style.history),
                        };
                        quota.windows.iter().take(most).map(line).collect()
                    };
                    cell.rows
                        .extend(rows(quota, if accounts > 1 { 2 } else { 5 }));
                    // The other accounts follow with their names.
                    for other in own.clone().filter(|other| *other != quota).take(2) {
                        cell.rows.push(name(other).into());
                        cell.rows.extend(rows(other, 2));
                    }
                } else {
                    let empty = if provider == Provider::CODEX {
                        "No recent local quota reading"
                    } else {
                        "No recent reading"
                    };
                    cell.rows.push(language.phrase(empty).to_owned().into());
                }
                if provider == Provider::CODEX {
                    cell.rows.extend(style.forecast.clone().map(Line::from));
                }
                let Some(tool) = provider.tool() else {
                    return (cell, expiry);
                };
                let sessions = snapshot.map_or(&[][..], |snapshot| &snapshot.sessions);
                let running = running(sessions, now).filter(|(row, _)| row.tool == tool);
                for (_, ends) in running.filter(|_| style.running) {
                    cell.running = true;
                    expiry = [expiry, ends].into_iter().flatten().min();
                }
                if show_sessions && let Some(snapshot) = snapshot {
                    let own = snapshot.sessions.iter().filter(|row| row.tool == tool);
                    cell.rows
                        .extend(session_rows(language, own.collect(), 3, false));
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
    let (shown, _) = limit_settings::shown(window.used?, style.show_used);
    let left = window.left()?;
    Some(Meter { left, shown })
}

fn tokens(language: Language, count: impl Display) -> String {
    let count = language.count(count);
    language.fill("{count} tokens", &[("count", &count)])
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

fn working_tools(running: &[&Session]) -> Vec<Tool> {
    let mut tools = Vec::new();
    for session in running {
        if !tools.contains(&session.tool) {
            tools.push(session.tool);
        }
    }
    tools
}

fn session_rows(
    language: Language,
    mut sessions: Vec<&Session>,
    limit: usize,
    by_tool: bool,
) -> Vec<Line> {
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
        let tokens = tokens(language, session.total());
        if by_tool {
            if heading.replace(session.tool) != Some(session.tool) {
                rows.push(Line::of(session.tool, session.tool.name().into()));
            }
            rows.push(format!("    {time}{tokens}").into());
        } else {
            let text = format!("{time}{} · {tokens}", session.tool.name());
            rows.push(Line::of(session.tool, text));
        }
    }
    rows
}

fn cost_row(language: Language, usage: &RangeUsage<'_>, style: &Style) -> Option<String> {
    let total = usage.totals?.into_iter().sum::<u128>();
    let (label, _, unpriced) = estimated_cost(usage.pricing?, style.currency, language);
    Some(if unpriced > 0 && unpriced < total {
        format!("{label} {}", language.phrase("(partial)"))
    } else {
        label
    })
}

fn rail_cost(usage: &RangeUsage<'_>, style: &Style, compact: Compact) -> String {
    usage
        .pricing
        .map(|report| report.pricing_totals())
        .filter(|(_, unpriced)| *unpriced == 0)
        .map_or_else(
            || "—".into(),
            |(cost, _)| style.currency.short_cost(cost, compact),
        )
}

fn tool_usage(facts: &Facts<'_>, period: Period, tool: Tool, style: &Style) -> Option<String> {
    let usage = facts.range(period);
    let count = usage.totals?[tool.index()];
    let language = facts.compact.language;
    let period = language.text(period.title());
    let mut row = format!("{period} · {}", tokens(language, count));
    let price = usage.pricing.and_then(|report| report.tools.get(&tool));
    if let Some(price) = price.filter(|price| u128::from(price.unpriced_tokens) < count) {
        let cost = style.currency.dashboard_cost(language, price.cost_usd);
        row.push_str(&format!(" · {cost}"));
        if price.unpriced_tokens > 0 {
            row.push(' ');
            row.push_str(language.phrase("(partial)"));
        }
    }
    Some(row)
}

pub(super) fn tool_rows(language: Language, counts: ByTool<u128>) -> Vec<Line> {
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
        .map(|(tool, count)| {
            let text = format!("{} · {}", tool.name(), tokens(language, count));
            Line::of(tool, text)
        })
        .collect();
    if !rest.is_empty() {
        let total: u128 = rest.iter().map(|(_, count)| count).sum();
        let others = language.fill("{count} other tools", &[("count", &rest.len())]);
        rows.push(format!("{others} · {}", tokens(language, total)).into());
    }
    rows
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::windows::surface_facts::tests::{with_facts, with_partial_facts};
    use eframe::egui;

    pub(in crate::windows) fn style(show_used: bool, automatic: bool) -> Style {
        let root = tempfile::tempdir().unwrap();
        Style {
            currency: currency::Settings::open(root.path()).display(),
            show_used,
            automatic,
            history: true,
            forecast: None,
            running: true,
            mask_emails: false,
            hidden: Vec::new(),
        }
    }

    #[test]
    fn the_reset_forecast_stands_on_the_codex_card_alone() {
        with_facts(None, |facts| {
            let mut style = style(false, false);
            style.forecast = Some("Reset forecast · 62% chance".into());
            for (provider, expected) in [(Provider::CODEX, 1), (Provider::CLAUDE, 0)] {
                let (cell, _) = Item::limits(provider).cell(facts, &style, Utc::now());
                let rows = cell.rows.iter();
                let found = rows.filter(|row| row.text.starts_with("Reset forecast"));
                assert_eq!(found.count(), expected);
            }
        });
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
                Item::Refresh,
            ])
            .collect()
    }

    #[test]
    fn a_card_lists_the_accounts_that_are_not_hidden() {
        use crate::windows::limit_readings::{Owner, Window, tests::quota};
        let account = |id, used| {
            let mut quota = quota(Provider::CLAUDE, vec![Window::timed(300, used, None)]);
            quota.owner = Owner {
                id,
                name: Some(format!("{id}@example.com")),
                away: false,
            };
            quota
        };
        let quotas = [account(1, 30.0), account(2, 80.0), account(3, 50.0)];
        let read = |account, hidden: &[u64]| {
            let item = Item::Limits {
                provider: Provider::CLAUDE,
                window: Choice::Primary,
                account,
                show_usage: false,
                show_sessions: false,
            };
            let mut style = style(false, false);
            (style.hidden, style.mask_emails) = (hidden.to_vec(), true);
            with_facts(None, |facts| {
                let facts = &Facts {
                    quotas: &quotas,
                    ..*facts
                };
                let (cell, _) = item.cell(facts, &style, Utc::now());
                let rows: Vec<_> = cell.rows.into_iter().map(|row| row.text).collect();
                (cell.value, rows.join("|"))
            })
        };
        let (value, rows) = read(Headline::Lowest, &[]);
        assert_eq!(value, "20%");
        assert!(rows.starts_with("Lowest of 3 accounts|5h 20% left|***@example.com|5h 70% left"));
        let (value, rows) = read(Headline::Lowest, &[2]);
        assert_eq!(value, "50%");
        assert!(rows.starts_with("Lowest of 2 accounts") && !rows.contains("20%"));
        assert_eq!(read(Headline::One(1), &[2]).0, "70%");
        // A hidden choice falls back to one that is shown.
        assert_eq!(read(Headline::One(2), &[2, 3]).0, "70%");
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
            ["400 tokens", "Codex · 140 tokens", "Claude · 260 tokens"]
        );
        let sessions = row(Item::RECENT);
        assert_eq!((sessions.label, sessions.value.as_str()), ("Sessions", "3"));
        assert_eq!(sessions.rows.len(), 3);
        let quota = row(Item::QUOTA);
        assert_eq!((quota.label, quota.value.as_str()), ("Quota", "9%"));
        assert!(texts(&quota)[0].starts_with("5h 64% left · resets "));
        assert_eq!(texts(&quota)[1], "7d 9% left");
        for cell in [today, sessions, quota] {
            assert_eq!(cell.detail, None);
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
            assert_eq!(cell.rows[0].meter, Some(Meter { left: 64.0, shown }));
            // The ring shows what is left, whatever the text says.
            assert_eq!(
                (cell.left, cell.provider),
                (Some(64.0), Some(Provider::CODEX))
            );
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
    fn a_card_shows_the_account_with_the_least_left() {
        let provider = Provider::find("deepseek").unwrap();
        let read = |session, weekly| {
            let windows = [(300, session), (10_080, weekly)];
            let windows =
                windows.map(|(minutes, used)| limit_readings::Window::timed(minutes, used, None));
            limit_readings::tests::quota(provider, windows.into())
        };
        let quotas = [read(10.0, 90.0), read(50.0, 20.0)];
        let (cell, _) = with_facts(None, |facts| {
            let facts = Facts {
                quotas: &quotas,
                ..*facts
            };
            Item::limits(provider).cell(&facts, &style(false, false), Utc::now())
        });
        assert_eq!(cell.value, "50%");
        assert_eq!(
            texts(&cell)[..3],
            ["Lowest of 2 accounts", "5h 50% left", "7d 80% left"]
        );
    }

    #[test]
    fn codex_shows_its_current_account_until_the_lowest_is_chosen() {
        let read = |used| {
            let windows = vec![limit_readings::Window::timed(300, used, None)];
            limit_readings::tests::quota(Provider::CODEX, windows)
        };
        let quotas = [read(10.0), read(70.0)];
        let value = |item: serde_json::Value| {
            let item: Item = serde_json::from_value(item).unwrap();
            with_facts(None, |facts| {
                let facts = Facts {
                    quotas: &quotas,
                    ..*facts
                };
                item.cell(&facts, &style(false, false), Utc::now()).0.value
            })
        };
        // A dock saved before this choice shows the current account too.
        let item = serde_json::json!({"type": "limits", "provider": "codex"});
        assert_eq!(value(item.clone()), "90%");
        let mut lowest = item;
        lowest["account"] = "lowest".into();
        assert_eq!(value(lowest), "30%");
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
        assert_eq!(running.working, Some(vec![Tool::Claude, Tool::Codex]));
        assert_eq!(running.rows.len(), 2);
        assert!(expiry.unwrap() <= Instant::now() + Duration::from_secs(361));
        assert!(cell(Item::limits(Provider::CODEX)).running);
        let (grouped, _) = sessions(false, true, Detail::Rate);
        assert_eq!(grouped.detail.as_deref(), Some("— tok/s"));
        assert_eq!(grouped.working, None);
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
        assert_eq!(texts(&active), ["43 tok/s", "12.3K TPM"]);
        assert_eq!(expiry, Some(reading.expires));
    }

    #[test]
    fn a_partial_cost_says_so_on_the_card() {
        let row = |facts: &Facts<'_>| {
            tool_usage(facts, Period::AllTime, Tool::Codex, &style(false, false)).unwrap()
        };
        let whole = with_facts(None, row);
        assert!(whole.contains('$') && !whole.contains("partial"), "{whole}");
        assert_eq!(with_partial_facts(row), format!("{whole} (partial)"));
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
                if let Some(edited) = editor(ui, items, *automatic, &[], &mut Vec::new()) {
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
        click(&mut items, &mut automatic, "Claude");
        assert!(!automatic);
        assert_eq!(items[3], Item::limits(Provider::CLAUDE));
        click(&mut items, &mut automatic, "Sessions");
        click(&mut items, &mut automatic, "Remove");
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
        act(&mut items, &mut automatic, "Today", Action::Focus);
        let down = egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        // An item locks the arrow keys one frame after it gets the focus.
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
            assert_eq!(editor(ui, &[], false, &[], &mut Vec::new()), None);
        });
        assert!(
            labels
                .keys()
                .any(|label| label.starts_with("The dock is empty"))
        );
    }

    #[test]
    fn a_dragged_item_drops_where_it_is_released() {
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
                if let Some(Some(edited)) = editor(ui, items, false, &[], &mut Vec::new()) {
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
            (center("Codex"), center("Yesterday"))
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
            ["Claude", "Today", "Yesterday", "Codex", "This week"]
        );
    }

    #[test]
    fn today_lists_every_tool_until_the_smallest_share_one_row() {
        let mut counts = crate::usage::core_counts(140, 260);
        for extra in 0..=Tool::ALL.len() - 2 {
            if extra > 0 {
                counts[extra + 1] = extra as u64;
            }
            let lines = tool_rows(Language::English, counts.map(u128::from));
            assert!(lines.iter().all(|line| match line.tool {
                Some(tool) => line.text.starts_with(tool.name()),
                None => line.text.contains("other tools"),
            }));
            let rows: Vec<_> = lines.into_iter().map(|line| line.text).collect();
            assert_eq!(rows.len(), (extra + 2).min(MAX_TOOL_ROWS));
            if extra + 2 <= MAX_TOOL_ROWS {
                assert_eq!(rows[..2], ["Codex · 140 tokens", "Claude · 260 tokens"]);
                assert!(!rows.iter().any(|row| row.contains("other tools")));
            } else {
                assert_eq!(rows[0], "Claude · 260 tokens");
                let hidden = extra as u64 - 4;
                assert_eq!(
                    rows[MAX_TOOL_ROWS - 1],
                    format!(
                        "{hidden} other tools · {} tokens",
                        crate::windows::format_tokens(hidden * (hidden + 1) / 2)
                    )
                );
            }
        }
    }
}
