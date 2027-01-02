//! The items on the rail, their settings and what each card shows.

use super::cards::{self, InUse, Kind, Line, Meter, Moment, breakdown};
use super::rail_motion::{Unit, Value};
use crate::desktop_locale::{Language, Text, language};
use crate::desktop_look::rows::{choices, menu, note, switch_row};
use crate::desktop_ui::Compact;
use crate::hub::shared_settings::has_address;
use crate::live_rate::RateUnit;
use crate::session_activity::State;
use crate::usage::Tool;
use crate::windows::codex_limits::account_switch::{Buttons, Cli};
use crate::windows::{
    Period, RangeUsage,
    appearance::Palette,
    composition::provider_mark,
    currency,
    limit_history::Chart,
    limit_readings::{self, Choice, Provider, Quota},
    limit_settings, limits_view, ordered_rows,
    surface_facts::{self, Facts, period_name},
    system_monitor::{Metric, dock::View},
};
use chrono::{DateTime, Utc};
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

pub(super) const MAX_ITEMS: usize = 24;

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
        #[serde(default)]
        all_devices: bool,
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
    /// How busy this computer is, or without a metric all devices.
    System {
        #[serde(default)]
        metric: Option<Metric>,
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
    pub(super) fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Usage { period: a, .. }, Self::Usage { period: b, .. }) => a == b,
            (Self::Limits { provider: a, .. }, Self::Limits { provider: b, .. }) => a == b,
            (Self::System { metric: a }, Self::System { metric: b }) => a == b,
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
            Self::System { metric } => metric.map_or("All devices", Metric::name),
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
            Self::LiveRate { per_minute, .. } => surface_facts::rate_unit(per_minute),
            Self::CacheHit => "Cache",
            Self::Limits { provider, .. } => provider.short_label(),
            Self::Sessions { .. } | Self::Refresh | Self::System { .. } => self.name(),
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
            Self::System { metric } => match metric {
                Some(Metric::Cpu) => "CPU",
                Some(Metric::Memory) => "RAM",
                Some(Metric::Gpu) => "GPU",
                Some(Metric::Network) => "NET",
                Some(Metric::Disk) => "DISK",
                Some(Metric::Storage) => "STORE",
                None => "ALL",
            },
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
            Self::LiveRate {
                per_minute,
                all_devices,
            } => {
                let units = [(false, "Tokens per second"), (true, "Tokens per minute")];
                choices(ui, "Rate", per_minute, &units);
                let scopes = [(false, "This device"), (true, "All devices")];
                choices(ui, "Device source", all_devices, &scopes);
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
            Self::System { .. } => note(
                ui,
                "Show CPU, memory, GPU, disk and network activity. Hub sharing is optional.",
            ),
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
                window_menu(ui, *provider, window, quotas);
                let own: Vec<_> = quotas
                    .iter()
                    .filter(|quota| quota.provider == *provider)
                    .map(|quota| &quota.owner)
                    .collect();
                let one = match *account {
                    Headline::One(id) => id,
                    _ => own.first().map_or(0, |owner| owner.id),
                };
                let mut accounts = vec![(Headline::Lowest, "Lowest remaining")];
                if Cli::of(*provider).is_some() {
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
    // The providers that are on, in their order.
    enabled: &[Provider],
    quotas: &[Quota],
    // Whether the monitor of the system is on.
    monitor: bool,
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
            let limits = if enabled.is_empty() {
                limit_readings::offered(quotas, None)
            } else {
                enabled.to_vec()
            };
            let limits = limits.into_iter();
            let usage = Period::HOME.map(|period| Item::Usage {
                period,
                show_cost: true,
            });
            let rates = [
                Item::LiveRate {
                    per_minute: false,
                    all_devices: false,
                },
                Item::CacheHit,
            ];
            let sessions = Item::Sessions {
                running_only: false,
                by_tool: false,
                detail: Detail::Tools,
            };
            let system: Vec<_> = Metric::LIVE
                .into_iter()
                .chain([Metric::Storage])
                .map(Some)
                .chain([None])
                .filter(|_| monitor)
                .map(|metric| Item::System { metric })
                .collect();
            let groups = [
                ("Limits", missing(limits.map(Item::limits).collect())),
                ("Usage", missing(usage.into_iter().chain(rates).collect())),
                ("Sessions", missing(vec![sessions])),
                ("System monitor", missing(system.clone())),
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

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cell {
    /// The name in the replays. It stays English.
    pub(super) label: &'static str,
    /// What the rail writes above the value.
    pub(super) caption: &'static str,
    pub(super) value: String,
    pub(super) detail: Option<String>,
    pub(super) measures: [Option<Value>; 2],
    pub(super) quota_key: Option<(u64, u32)>,
    /// The tools at work, whose logos are below the value. The first one was used last.
    pub(super) working: Option<Vec<Tool>>,
    /// Whose quota it is. Its mark sits in a ring in place of the label.
    pub(super) provider: Option<Provider>,
    /// What remains of the quota on the rail.
    pub(super) left: Option<f64>,
    /// What its colour warns about: the tightest window, unless one was chosen.
    pub(super) tightest: Option<f64>,
    /// A session of this provider's tool is running.
    pub(super) running: bool,
    /// One of its sessions waits for an answer.
    pub(super) waiting: bool,
    /// The quota is an old one of another computer, so it warns of nothing.
    pub(super) stale: bool,
    /// A part of the computer, whose mark sits in a ring, or all devices, and how far the ring is
    /// filled.
    pub(super) system: Option<(Option<Metric>, Option<f64>)>,
    /// It has the picture of a button in place of a value.
    pub(super) button: bool,
    /// Whether the rate is live, which the dot in front of the note shows.
    pub(super) live: Option<bool>,
    pub(super) title: String,
    /// What stands at the end of the title.
    pub(super) note: String,
    pub(super) hint: &'static str,
    pub(super) rows: Vec<Line>,
    /// The rows with the models in place of the tools, when there are any.
    pub(super) models: Vec<Line>,
}

impl Cell {
    /// The rows with these groups of sessions open.
    pub(super) fn shown(&self, models: bool, open: &BTreeSet<String>) -> Vec<&Line> {
        let rows = if models && !self.models.is_empty() {
            &self.models
        } else {
            &self.rows
        };
        let fits = |line: &&Line| {
            line.within
                .as_ref()
                .is_none_or(|group| open.contains(group))
        };
        rows.iter().filter(fits).collect()
    }
}

pub(super) struct Cells {
    pub(super) cells: Vec<Cell>,
    /// When a reading on the rail runs out.
    pub(super) next: Option<Instant>,
}

pub(super) struct Style {
    pub(super) system: Arc<View>,
    pub(super) palette: Palette,
    /// The gauges show what is left of a context.
    pub(super) context_left: bool,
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
    /// The accounts that Codex on this computer can be switched to.
    pub(super) switches: Buttons,
    pub(super) compact: Compact,
    /// What the last refresh does.
    pub(super) refresh: Option<&'static str>,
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
    pub(super) fn cell(
        self,
        facts: &Facts<'_>,
        style: &Style,
        now: DateTime<Utc>,
    ) -> (Cell, Option<Instant>) {
        let language = facts.compact.language;
        let mut cell = Cell {
            label: self.rail_label(),
            caption: match self {
                Self::LiveRate { .. } => self.rail_label(),
                _ => language.phrase(self.glyph()),
            },
            value: "—".into(),
            detail: None,
            measures: [None; 2],
            quota_key: None,
            working: None,
            provider: None,
            left: None,
            tightest: None,
            running: false,
            waiting: false,
            stale: false,
            system: None,
            button: false,
            live: None,
            title: language.phrase(self.name()).into(),
            note: String::new(),
            hint: language.phrase("Click to open Home"),
            rows: Vec::new(),
            models: Vec::new(),
        };
        let snapshot = facts.usage.snapshot;
        let mut expiry = None;
        match self {
            Self::Usage { period, show_cost } => {
                cell.title = language.text(period.title()).into();
                let usage = facts.range(period);
                if let Some(scope) = facts.all_devices_scope(language, Some(period)) {
                    cell.note = scope.into();
                }
                if let Some((totals, total)) = usage.totals.zip(usage.tokens()) {
                    cell.value = facts.compact.tray_count(total);
                    cell.measures[0] = Some(Value(total as f64, Unit::Tokens));
                    let cost = cost_row(language, &usage, style);
                    cell.rows.push(cards::total(language, total, cost));
                    let aliases = facts.details.aliases;
                    let models = usage.pricing.map_or(Vec::new(), |report| {
                        cards::model_parts(report, aliases, style.palette)
                    });
                    let models = breakdown(models, facts.compact);
                    if !models.is_empty() {
                        cell.models = [cell.rows.clone(), models].concat();
                    }
                    let tools = cards::tool_parts(totals, style.palette);
                    let tools = breakdown(tools, facts.compact);
                    if tools.is_empty() {
                        let empty = language.phrase("No usage recorded");
                        cell.rows.push(empty.to_owned().into());
                    }
                    cell.rows.extend(tools);
                } else {
                    let text = language.text(Text::UsageUnavailable);
                    cell.rows.push(text.to_owned().into());
                }
                if show_cost {
                    let cost = rail_cost(&usage);
                    cell.detail = Some(cost.map_or_else(
                        || "—".into(),
                        |cost| cost.label(facts.compact, style.currency),
                    ));
                    cell.measures[1] = cost;
                }
            }
            Self::LiveRate {
                per_minute,
                all_devices,
            } => {
                let reading = facts.rate_for(all_devices);
                cell.value = facts.format_rate(reading, per_minute).0;
                cell.measures[0] = reading.map(|rate| {
                    let value = if per_minute {
                        rate.tokens_per_minute
                    } else {
                        rate.tokens_per_second
                    };
                    Value(value, Unit::Rate)
                });
                let unit = match per_minute {
                    true => RateUnit::TokensPerMinute,
                    false => RateUnit::TokensPerSecond,
                };
                let (state, rows, until) = cards::live_rate(facts, unit, all_devices);
                cell.rows = rows;
                cell.note = language.phrase(state).into();
                cell.live = Some(state == "Live");
                let rate = reading.map(|reading| reading.expires);
                expiry = [until, rate].into_iter().flatten().min();
            }
            Self::Sessions {
                running_only,
                by_tool,
                detail,
            } => {
                cell.title = language.text(Text::Sessions).into();
                cell.hint = language.phrase("Click to open Session history");
                let Some(snapshot) = snapshot else {
                    let text = language.phrase("Sessions unavailable");
                    cell.rows.push(text.to_owned().into());
                    return (cell, None);
                };
                let rows = cards::sessions(facts, now);
                let limit = if style.automatic { 3 } else { 6 };
                let shown = cards::recent(&rows, limit, running_only);
                let running = || rows.iter().filter(|row| row.state == State::Running);
                expiry = cards::expiry(running().chain(shown.iter().copied()));
                let counted = if detail == Detail::None {
                    snapshot.sessions.len()
                } else {
                    running().count()
                };
                cell.value = counted.to_string();
                cell.measures[0] = Some(Value(counted as f64, Unit::Count));
                match detail {
                    Detail::None => (),
                    Detail::Tools => cell.working = Some(cards::tools_of(running())),
                    Detail::Rate => {
                        let rate = facts.rate.map(|reading| reading.expires);
                        expiry = [expiry, rate].into_iter().flatten().min();
                        let (value, unit) = facts.rate_text(false);
                        cell.detail = Some(format!("{value} {unit}"));
                        cell.measures[1] = facts
                            .rate
                            .map(|rate| Value(rate.tokens_per_second, Unit::LabelledRate));
                    }
                }
                if by_tool {
                    cell.rows = cards::sessions_by_tool(&shown, facts.compact, style);
                } else {
                    cell.note = cards::activity_counts(language, &rows);
                    cell.rows = cards::session_rows(shown, true, facts.compact, style);
                }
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
                cell.title = language.phrase("Cache hit rate").into();
                cell.note = language.text(Text::Today).into();
                let mut read = crate::usage::Tokens::default();
                let summed = snapshot.is_some_and(|snapshot| {
                    snapshot.tools.values().all(|row| read.add(*row).is_ok())
                });
                if let Some(rate) = cards::cache_rate(language, read).filter(|_| summed) {
                    cell.rows = cards::cache(facts, read, &rate);
                    cell.value = rate;
                    let total = u128::from(read.input)
                        + u128::from(read.cache_read)
                        + u128::from(read.cache_write);
                    cell.measures[0] = Some(Value(
                        100.0 * read.cache_read as f64 / total as f64,
                        Unit::CachePercent,
                    ));
                } else {
                    let text = language.phrase("No cache data today");
                    cell.rows.push(text.to_owned().into());
                }
            }
            Self::System { metric } => {
                cell.hint = language.phrase("System monitor");
                if let Some(metric) = metric {
                    let (value, share) = style.system.rail(metric);
                    if metric == Metric::Storage {
                        cell.note.clone_from(&value);
                    }
                    cell.value = value;
                    cell.system = Some((Some(metric), share));
                    cell.rows = style.system.card(metric, language);
                } else {
                    cell.value = style.system.devices().to_string();
                    cell.system = Some((None, None));
                    cell.rows = style.system.fleet(language);
                }
            }
            Self::Refresh => {
                cell.title = language.phrase("Refresh usage and limits").into();
                cell.hint = language.phrase("Click to refresh");
                cell.button = true;
                let told = style.refresh.unwrap_or("Refresh Now");
                cell.value = language.phrase(told).into();
            }
            Self::Limits {
                provider,
                window,
                account,
                show_usage,
                show_sessions,
            } => {
                cell.title = provider.label().into();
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
                // The account in use has the headline only while it has a reading.
                let used = |quota: &Quota| {
                    limits_view::whose(facts.details.accounts, quota).is_some_and(|own| own.1)
                };
                let current = account == Headline::Active
                    && (provider == Provider::CODEX
                        || Cli::of(provider).is_some() && own.clone().any(used));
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
                    let automatic = window == Choice::Primary;
                    if let Some(window) = quota.headline(window) {
                        cell.value = window.value(language, style.show_used);
                        cell.left = window.left();
                        let lefts = quota.account().filter_map(limit_readings::Window::left);
                        cell.tightest = if automatic {
                            lefts.chain(cell.left).min_by(f64::total_cmp)
                        } else {
                            cell.left
                        };
                        cell.measures[0] = window.used.map(|used| {
                            Value(
                                limit_settings::shown(used, style.show_used).0,
                                Unit::Percent,
                            )
                        });
                        cell.quota_key = Some((quota.owner.id, window.id()));
                    }
                    cell.stale = quota.stale;
                    if accounts == 1 {
                        cell.note = plan(quota);
                    }
                    let name = |quota: &Quota| {
                        let index = own.clone().position(|other| other == quota);
                        let index = index.unwrap_or(0);
                        quota.owner.label(language, index, style.mask_emails)
                    };
                    if accounts > 1 && !matches!(account, Headline::One(_)) {
                        let label = if current {
                            language.phrase("Current account").into()
                        } else {
                            language.fill("Lowest of {count} accounts", &[("count", &accounts)])
                        };
                        cell.rows.push(Line::caption(label, String::new()));
                    }
                    let rows = |quota: &Quota, most| -> Vec<Line> {
                        let line = |window: &limit_readings::Window| Line {
                            kind: Kind::Window,
                            value: limit_readings::reading(language, window, style.show_used),
                            meter: meter(window, style),
                            history: Chart::new(quota, window, now).filter(|_| style.history),
                            resets: window.reset.map(|reset| (window.end, reset)),
                            ..window.title(language, false).into()
                        };
                        let windows = quota.windows.iter().take(most).map(line);
                        let mut rows = Vec::new();
                        if quota.stale || accounts == 1 {
                            rows.push(read_at(quota));
                        }
                        rows.extend(windows);
                        rows.extend(quota.windows.iter().take(most).filter_map(|window| {
                            let text = limits_view::amount(
                                language,
                                style.compact,
                                window,
                                style.show_used,
                            )?;
                            Some(Line::caption(window.title(language, false), text))
                        }));
                        let details = quota.accounts.first();
                        let credits = details.and_then(|account| account.credits.clone());
                        rows.extend(credits.map(|credits| Line {
                            value: limit_readings::credits_text(&credits),
                            ..language.phrase("Credits").to_owned().into()
                        }));
                        let resets = limits_view::resets(language, details, now);
                        rows.extend(resets.map(|(count, ends)| {
                            let ends = match ends.as_str() {
                                "" => ends,
                                ends => language.fill("Expires {value}", &[("value", &ends)]),
                            };
                            Line::caption(count, ends)
                        }));
                        rows
                    };
                    let in_use = |quota: &Quota| {
                        let cli = Cli::of(provider)?;
                        let (slot, current) = limits_view::whose(facts.details.accounts, quota)?;
                        let mut buttons = style.switches.iter();
                        let button = buttons.find(|own| own.0 == cli && Some(own.1) == slot);
                        let button =
                            button.map(|&(cli, slot, state)| InUse::Switch(cli, slot, state));
                        current.then_some(InUse::Current).or(button)
                    };
                    let title = |quota: &Quota| Line {
                        value: plan(quota),
                        in_use: in_use(quota),
                        ..name(quota).into()
                    };
                    if accounts > 1 {
                        cell.rows.push(title(quota));
                    }
                    cell.rows
                        .extend(rows(quota, if accounts > 1 { 2 } else { 5 }));
                    // The other accounts follow with their names.
                    for other in own.clone().filter(|other| *other != quota) {
                        cell.rows.push(title(other));
                        cell.rows.extend(rows(other, 2));
                    }
                } else {
                    let mut known = facts.details.accounts.iter();
                    let known = known.find(|account| account.entry().id == provider.entry().id);
                    let status =
                        known.map_or("Unavailable", |own| limits_view::status_text(own.status));
                    cell.note = language.phrase(status).into();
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
                let mut sessions = cards::sessions(facts, now);
                sessions.retain(|row| row.tool == tool);
                let working =
                    |state| style.running && sessions.iter().any(|row| row.state == state);
                cell.running = working(State::Running);
                cell.waiting = working(State::Waiting);
                let shown = if show_sessions {
                    cards::recent(&sessions, 3, false)
                } else {
                    Vec::new()
                };
                if !shown.is_empty() {
                    let title = language.text(Text::Sessions).to_owned();
                    let activity = cards::activity_counts(language, &sessions);
                    cell.rows.push(Line::section(title, activity));
                }
                let active = sessions.iter().filter(|row| row.state != State::Idle);
                let changes = cards::expiry(active.chain(shown.iter().copied()));
                expiry = [expiry, changes].into_iter().flatten().min();
                let rows = cards::session_rows(shown, false, facts.compact, style);
                cell.rows.extend(rows);
                if show_usage {
                    for period in [Period::Today, Period::Month] {
                        cell.rows.extend(tool_usage(facts, period, tool, style));
                    }
                }
            }
        }
        (cell, expiry)
    }
}

fn meter(window: &limit_readings::Window, style: &Style) -> Option<Meter> {
    let (shown, _) = limit_settings::shown(window.used?, style.show_used);
    let left = window.left()?;
    Some(Meter {
        left: Some(left),
        shown,
        color: None,
        quiet: window.kind != limit_readings::Kind::Session,
    })
}

/// The plan of an account. An address in its place says nothing about the plan.
fn plan(quota: &Quota) -> String {
    let plan = quota.accounts.first().and_then(|own| own.plan.clone());
    plan.filter(|plan| !has_address(plan)).unwrap_or_default()
}

/// When a quota was read. An old one says which device it is from.
fn read_at(quota: &Quota) -> Line {
    let origin = quota.accounts.first().and_then(|own| own.origin.as_ref());
    let device = origin.and_then(|origin| origin.device.clone());
    let device = device.filter(|_| quota.stale).unwrap_or_default();
    Line {
        moment: Some(Moment::Read(quota.checked, quota.stale)),
        ..Line::caption(device, String::new())
    }
}

/// The windows that the accounts of a provider have now.
fn window_menu(ui: &mut Ui, provider: Provider, chosen: &mut Choice, quotas: &[Quota]) {
    let language = language(ui);
    let own = quotas.iter().filter(|quota| quota.provider == provider);
    let mut choices: Vec<(Choice, String)> = [Choice::Primary, Choice::Lowest]
        .into_iter()
        .filter_map(|choice| {
            let (_, name) = Choice::ALL.iter().find(|(known, _)| *known == choice)?;
            Some((choice, language.phrase(name).to_owned()))
        })
        .collect();
    for window in own.flat_map(|quota| &quota.windows) {
        let choice = Choice::Window(window.id());
        if window.used.is_some() && !choices.iter().any(|(known, _)| *known == choice) {
            choices.push((choice, window.title(language, false)));
        }
    }
    if !choices.iter().any(|(known, _)| known == chosen) {
        let kind = Choice::ALL.iter().find(|(known, _)| known == chosen);
        let name = kind.map_or("Selected window unavailable", |(_, name)| name);
        choices.push((*chosen, language.phrase(name).to_owned()));
    }
    let shown = choices.iter().find(|(known, _)| known == chosen);
    let shown = shown.map_or("", |(_, name)| name);
    let names = choices.iter().map(|(_, name)| name);
    if let Some(index) = menu(ui, "Quota window", shown, names) {
        *chosen = choices[index].0;
    }
}

fn cost_row(language: Language, usage: &RangeUsage<'_>, style: &Style) -> Option<String> {
    let total = usage.tokens()?;
    let (cost, unpriced) = usage.pricing?.pricing_totals();
    Some(
        style
            .currency
            .reported_cost(language, cost, total, unpriced),
    )
}

fn rail_cost(usage: &RangeUsage<'_>) -> Option<Value> {
    let (report, total) = usage.pricing.zip(usage.tokens())?;
    let (cost, unpriced) = report.pricing_totals();
    crate::scanner_report::known_cost(cost, total, unpriced).then_some(Value(
        cost,
        Unit::Cost {
            partial: unpriced != 0,
        },
    ))
}

fn tool_usage(facts: &Facts<'_>, period: Period, tool: Tool, style: &Style) -> Option<Line> {
    let usage = facts.range(period);
    let count = usage.totals?[tool.index()];
    let language = facts.compact.language;
    let price = usage.pricing.and_then(|report| report.tools.get(&tool));
    let price = price.filter(|price| {
        crate::scanner_report::known_cost(price.cost_usd, count, price.unpriced_tokens.into())
    });
    let cost = price.map(|price| {
        let unpriced = price.unpriced_tokens.into();
        style
            .currency
            .reported_cost(language, price.cost_usd, count, unpriced)
    });
    Some(Line {
        kind: Kind::Tile,
        value: facts.compact.count(count),
        note: cost.unwrap_or_default(),
        ..language.text(period.title()).to_owned().into()
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::desktop_ui::Compact;
    use crate::windows::surface_facts::tests::{with_facts, with_partial_facts};
    use eframe::egui;
    use std::time::Duration;

    pub(in crate::windows) fn style(show_used: bool, automatic: bool) -> Style {
        let root = tempfile::tempdir().unwrap();
        Style {
            palette: Palette::for_dark(true),
            context_left: false,
            currency: currency::Settings::open(root.path()).display(),
            show_used,
            automatic,
            history: true,
            forecast: None,
            running: true,
            mask_emails: false,
            hidden: Vec::new(),
            switches: Vec::new(),
            compact: Compact::default(),
            refresh: None,
            system: Arc::new(crate::windows::system_monitor::dock::tests::view()),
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
                Item::LiveRate {
                    per_minute: false,
                    all_devices: false,
                },
                Item::Sessions {
                    running_only: false,
                    by_tool: true,
                    detail: Detail::Tools,
                },
                Item::CacheHit,
                Item::Refresh,
            ])
            .chain(Metric::ALL.map(|metric| Item::System {
                metric: Some(metric),
            }))
            .chain([Item::System { metric: None }])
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
                mark: None,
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
                let rows: Vec<_> = cell.rows.iter().map(Line::whole).collect();
                (cell.value, rows.join("|"))
            })
        };
        let (value, rows) = read(Headline::Lowest, &[]);
        assert_eq!(value, "20%");
        assert!(rows.starts_with(
            "Lowest of 3 accounts|***@example.com|Session · 20% left|***@example.com|Session · 70% left"
        ));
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

    fn texts(cell: &Cell) -> Vec<String> {
        cell.rows.iter().map(Line::whole).collect()
    }

    #[test]
    fn the_first_three_rows_keep_their_labels_values_and_cards() {
        let row = |item| read(item, false, true).0;
        let today = row(Item::TODAY);
        assert_eq!((today.label, today.value.as_str()), ("Today", "400"));
        assert_eq!(today.title, "Today");
        assert_eq!(
            texts(&today),
            ["400", "Claude · 260 · 65%", "Codex · 140 · 35%"]
        );
        let sessions = row(Item::RECENT);
        assert_eq!((sessions.label, sessions.value.as_str()), ("Sessions", "3"));
        // Each has its name above its age.
        assert_eq!(sessions.rows.len(), 6);
        let quota = row(Item::QUOTA);
        assert_eq!((quota.label, quota.value.as_str()), ("Quota", "9%"));
        assert!(texts(&quota)[0].starts_with("Updated "));
        assert_eq!(
            texts(&quota)[1..3],
            ["Session · 64% left", "Weekly · 9% left"]
        );
        assert!(quota.rows[1].resets.is_some() && quota.rows[2].resets.is_none());
        for cell in [today, sessions, quota] {
            assert_eq!(cell.detail, None);
        }
    }

    #[test]
    fn limits_follow_used_and_remaining_and_colours_follow_what_is_left() {
        for (show_used, value, first, shown) in [
            (false, "64%", "Session · 64% left", 64.0),
            (true, "36%", "Session · 36% used", 36.0),
        ] {
            let (cell, expiry) = read(Item::limits(Provider::CODEX), show_used, false);
            assert_eq!((cell.label, cell.value.as_str()), ("Codex", value));
            assert!(texts(&cell)[1].starts_with(first));
            let meter = Meter {
                left: Some(64.0),
                shown,
                color: None,
                quiet: false,
            };
            assert_eq!(cell.rows[1].meter, Some(meter));
            // The ring shows what is left, whatever the text says.
            assert_eq!(
                (cell.left, cell.provider),
                (Some(64.0), Some(Provider::CODEX))
            );
            assert!(expiry.is_some());
            assert!(texts(&cell).contains(&"Today · 140".to_owned()));
            assert_eq!(cell.rows.len(), 7);
        }
        let missing = Provider::find("deepseek").unwrap();
        let (cell, expiry) = read(Item::limits(missing), false, false);
        assert_eq!(cell.value, "--");
        assert_eq!(
            (texts(&cell), expiry),
            (vec!["No recent reading".to_owned()], None)
        );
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
            [&texts(&cell)[..1], &texts(&cell)[2..4]].concat(),
            [
                "Lowest of 2 accounts",
                "Session · 50% left",
                "Weekly · 80% left"
            ]
        );
    }

    #[test]
    fn a_dock_can_follow_one_window_of_an_account() {
        use crate::desktop_look::rows::drawn;
        let provider = Provider::find("deepseek").unwrap();
        let windows = [(300, 10.0), (10_080, 90.0)];
        let windows =
            windows.map(|(minutes, used)| limit_readings::Window::timed(minutes, used, None));
        let weekly = Choice::Window(windows[1].id());
        assert_ne!(windows[0].id(), windows[1].id());
        let quotas = [limit_readings::tests::quota(provider, windows.into())];
        let mut item = Item::limits(provider);
        let Item::Limits { window, .. } = &mut item else {
            unreachable!()
        };
        *window = weekly;
        // It is still the same window after a restart.
        let saved = serde_json::to_value(item).unwrap();
        assert_eq!(serde_json::from_value::<Item>(saved).unwrap(), item);
        let value = with_facts(None, |facts| {
            let facts = Facts {
                quotas: &quotas,
                ..*facts
            };
            item.cell(&facts, &style(false, false), Utc::now()).0.value
        });
        assert_eq!(value, "10%");

        let shown = |quotas: &[Quota], chosen: Choice| {
            let mut left = chosen;
            let labels = drawn(|ui| window_menu(ui, provider, &mut left, quotas));
            assert_eq!(left, chosen);
            labels.into_keys().collect::<Vec<_>>()
        };
        let title = quotas[0].windows[1].title(Language::English, false);
        assert!(shown(&quotas, weekly).contains(&title));
        // The account no longer has it.
        let missing = "Selected window unavailable".to_owned();
        assert!(shown(&[], weekly).contains(&missing));
        assert!(!shown(&[], Choice::Primary).contains(&missing));
    }

    #[test]
    fn every_provider_that_is_on_can_be_added() {
        let enabled = ["deepseek", "claude"].map(|name| Provider::find(name).unwrap());
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let frame = |events| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700.0, 900.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                editor(ui, &[], false, &enabled, &[], true, &mut Vec::new());
            });
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap().nodes
        };
        let nodes = frame(Vec::new());
        let add = nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Add item"));
        let request = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: add.unwrap().0,
            data: None,
        };
        frame(vec![egui::Event::AccessKitActionRequest(request)]);
        let nodes = frame(Vec::new());
        let offered = |name| nodes.iter().any(|(_, node)| node.label() == Some(name));
        assert!(offered("DeepSeek") && offered("Claude") && !offered("Codex"));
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
        assert_eq!(
            texts(&total)[..2],
            ["1,240,000 · $12.34", "Codex · 1M · 81%"]
        );
        let month = cell(Item::Usage {
            period: Period::Month,
            show_cost: true,
        });
        assert_eq!(
            (month.value.as_str(), month.detail.as_deref()),
            ("—", Some("—"))
        );
        let cache = cell(Item::CacheHit);
        assert_eq!(cache.value, "75.0%");
        assert_eq!(texts(&cache), ["75.0%", "Hit · 300", "Miss · 100"]);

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
        assert_eq!(
            (running.rows.len(), running.note.as_str()),
            (4, "2 running")
        );
        assert!(expiry.unwrap() <= Instant::now() + Duration::from_secs(361));
        assert!(cell(Item::limits(Provider::CODEX)).running);
        let (grouped, _) = sessions(false, true, Detail::Rate);
        assert_eq!(grouped.detail.as_deref(), Some("— tok/s"));
        assert_eq!(grouped.working, None);
        assert_eq!(grouped.rows.len(), 8);
        assert_eq!(texts(&grouped)[0], "Claude · 1 running");

        let idle = cell(Item::LiveRate {
            per_minute: false,
            all_devices: false,
        });
        assert_eq!((idle.label, idle.value.as_str()), ("tok/s", "—"));
        let reading = crate::live_rate::Reading {
            tokens_per_second: 42.5,
            tokens_per_minute: 12_345.0,
            expires: Instant::now() + Duration::from_secs(8),
        };
        let (active, expiry) = with_facts(Some(reading), |facts| {
            Item::LiveRate {
                per_minute: true,
                all_devices: false,
            }
            .cell(facts, &style(false, false), Utc::now())
        });
        assert_eq!((active.label, active.value.as_str()), ("TPM", "12.3K"));
        assert_eq!(texts(&active), ["— · TPM"]);
        assert_eq!(
            (active.note.as_str(), active.live),
            ("Waiting for activity", Some(false))
        );
        assert_eq!(expiry, Some(reading.expires));
    }

    #[test]
    fn a_partial_cost_says_so_on_the_card() {
        let row = |facts: &Facts<'_>| {
            let usage = tool_usage(facts, Period::AllTime, Tool::Codex, &style(false, false));
            usage.unwrap().whole()
        };
        let whole = with_facts(None, row);
        assert!(whole.contains('$') && !whole.contains("partial"), "{whole}");
        assert_eq!(
            with_partial_facts(row),
            format!("{whole} + 5 unpriced tokens")
        );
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
                if let Some(edited) = editor(ui, items, *automatic, &[], &[], true, &mut Vec::new())
                {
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
            assert_eq!(
                editor(ui, &[], false, &[], &[], true, &mut Vec::new()),
                None
            );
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
                if let Some(Some(edited)) =
                    editor(ui, items, false, &[], &[], true, &mut Vec::new())
                {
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
    fn today_lists_every_tool() {
        let mut counts = crate::usage::core_counts(140, 260);
        for extra in 0..=Tool::ALL.len() - 2 {
            if extra > 0 {
                counts[extra + 1] = extra as u64;
            }
            let parts = cards::tool_parts(counts.map(u128::from), Palette::for_dark(true));
            let lines = breakdown(parts, Compact::default());
            assert_eq!(lines.len(), extra + 2);
            assert_eq!(lines[0].text, "Claude");
            assert_eq!(lines[0].value, "260");
            assert!(lines.iter().all(|line| line.mark.is_some()));
        }
    }
}
