//! The rows of a card.

use super::items::Style;
use crate::desktop_locale::{Language, Text};
use crate::desktop_look::marks::Mark;
use crate::desktop_ui::Compact;
use crate::live_rate::RateUnit;
use crate::session_activity::{Context, State};
use crate::transcripts::process_tool;
use crate::usage::{
    ByTool, HOME_MAX_ROWS, HomeSession, ModelReport, Session, Tokens, Tool, minutes_left,
};
use crate::windows::codex_limits::account_switch::{Button, Cli};
use crate::windows::{
    Palette,
    home::{
        model_rows::{combine_models, model_mark},
        session_rows::{
            PreviewRow, UNDER_A_MINUTE, ago, claude_process_title, model_line, preview_rows,
            session_name,
        },
        usage_lines::percent,
    },
    limit_history::Chart,
    limit_readings::End,
    model_settings, rate_chart,
    sessions::context_color,
    surface_facts::Facts,
    system_monitor::{Metric, dock::CardPlot},
};
use chrono::{DateTime, Utc};
use eframe::egui::{Color32, ColorImage, Pos2};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One row of a card.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::windows) struct Line {
    pub(in crate::windows) kind: Kind,
    /// The logo in front of the text.
    pub(in crate::windows) mark: Option<Mark<'static>>,
    /// What a session does, and whether its last turn ended.
    pub(in crate::windows) state: Option<(State, bool)>,
    pub(in crate::windows) text: String,
    /// What stands at the right end.
    pub(in crate::windows) value: String,
    /// A quieter text: the cost below a total, or the share after an amount.
    pub(in crate::windows) note: String,
    /// When the limit of a window starts again, or ends.
    pub(in crate::windows) resets: Option<(End, DateTime<Utc>)>,
    /// The share of a small bar before the value, in percent, and the color of both.
    pub(in crate::windows) gauge: Option<(u8, Option<Color32>)>,
    pub(in crate::windows) meter: Option<Meter>,
    /// What the row shows when it opens.
    pub(in crate::windows) history: Option<Chart>,
    /// The recent rates, drawn in place of the row.
    pub(in crate::windows) curve: Vec<Pos2>,
    /// A click on the row changes the unit of the live rate.
    pub(in crate::windows) switches: bool,
    /// The time that the text also names.
    pub(in crate::windows) moment: Option<Moment>,
    /// When the prompt cache runs out, whose minutes take the place of the value.
    pub(in crate::windows) cache_ends_ms: Option<i64>,
    /// The group of sessions that a click opens.
    pub(in crate::windows) opens: Option<String>,
    /// The group that has to be open to show this row.
    pub(in crate::windows) within: Option<String>,
    /// Whether a CLI on this computer uses the account that this row names, or can.
    pub(in crate::windows) in_use: Option<InUse>,
    /// The icon of a program, in place of a logo.
    pub(in crate::windows) icon: Option<Arc<ColorImage>>,
    /// How busy this computer was.
    pub(in crate::windows) plot: Option<CardPlot>,
    /// How busy a device is, one short value for each part of it.
    pub(in crate::windows) strip: Vec<(Metric, String)>,
    /// Names with a value each, and the colour of the name.
    pub(in crate::windows) pairs: Vec<(String, String, Option<Color32>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::windows) enum InUse {
    Current,
    /// The button that the CLI gets the account of this slot with.
    Switch(Cli, u64, Button),
}

/// It is written when the row is drawn, so nothing has to follow it while the card is closed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::windows) enum Moment {
    /// When a limit was read, and whether that is too long ago.
    Read(DateTime<Utc>, bool),
    /// The last use of a session, and whether it still works.
    Used(i64, bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::windows) enum Kind {
    #[default]
    Plain,
    Caption,
    /// It belongs to the row above it.
    Below,
    Figure,
    /// The tokens of a range, above their cost.
    Total,
    /// A tool or a model with its share, above a bar.
    Part,
    /// A limit with its bar and its reset. Two of them stand side by side.
    Window,
    /// The title of a new part of the card.
    Section,
    /// The usage of a provider in a range, in a box beside another one.
    Tile,
    /// The live rate with its unit, the other unit below it and its curve beside it.
    Rate,
    /// A bar alone.
    Bar,
    /// A dot with a name above an amount, beside another one.
    Reading,
    /// The line of a part of the computer, with its scale and its time.
    Plot,
    /// Short values beside each other, each below its icon.
    Strip,
    /// A program with its icon, a small bar and its value.
    Task,
    /// One large value, or the values of two directions behind their names.
    Amounts,
    /// Names above their values, side by side with a line between them.
    Stats,
    /// A device, and at the end whether it is this one.
    Device,
    /// A remark in place of rows, or above them.
    Quiet,
}

/// `left` is what remains of a quota, and `shown` the share to fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::windows) struct Meter {
    pub(in crate::windows) left: Option<f64>,
    pub(in crate::windows) shown: f64,
    /// `None` takes the color of the card.
    pub(in crate::windows) color: Option<Color32>,
    /// The longer windows of a quota stand back behind its session.
    pub(in crate::windows) quiet: bool,
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl Line {
    pub(in crate::windows) fn caption(text: String, value: String) -> Self {
        Self {
            kind: Kind::Caption,
            value,
            ..text.into()
        }
    }

    pub(in crate::windows) fn section(text: String, value: String) -> Self {
        Self {
            kind: Kind::Section,
            ..Self::caption(text, value)
        }
    }

    pub(super) fn label(&self, language: Language, now: DateTime<Utc>) -> Cow<'_, str> {
        let text = self.text.as_str();
        let parts = match self.moment {
            None => return text.into(),
            Some(Moment::Read(at, false)) => {
                let time = language.age(at, now);
                [
                    language.fill("Updated {time}", &[("time", &time)]),
                    text.into(),
                ]
            }
            Some(Moment::Read(at, true)) => {
                let time = language.age(at, now);
                [
                    format!("{} · {time}", language.phrase("Stale")),
                    text.into(),
                ]
            }
            Some(Moment::Used(at, working)) => {
                let age = ago(Some(at), now);
                // The mark already says that it just did something.
                let known = working && age == UNDER_A_MINUTE;
                [text.into(), if known { String::new() } else { age }]
            }
        };
        joined(&parts).into()
    }

    pub(super) fn end(&self, language: Language, now: DateTime<Utc>) -> Cow<'_, str> {
        match self.cache_ends_ms.and_then(|ends| minutes_left(ends, now)) {
            Some(minutes) => language
                .fill("Cache {minutes}m", &[("minutes", &minutes)])
                .into(),
            None => self.value.as_str().into(),
        }
    }

    /// The whole row in one text, for the replays.
    pub(in crate::windows) fn whole(&self) -> String {
        let (language, now) = (Language::English, Utc::now());
        let mut parts = vec![
            self.label(language, now).into_owned(),
            self.end(language, now).into_owned(),
        ];
        let pairs = self.pairs.iter();
        parts.extend(pairs.map(|(name, value, _)| format!("{name} {value}").trim().to_owned()));
        if let Some(plot) = &self.plot {
            parts.extend([plot.most.clone(), plot.end.clone()]);
        }
        let strip: Vec<_> = self.strip.iter().map(|(_, value)| value.as_str()).collect();
        parts.extend([strip.join(" "), self.note.clone()]);
        joined(&parts)
    }
}

fn joined(parts: &[impl AsRef<str>]) -> String {
    let parts = parts.iter().map(AsRef::as_ref);
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}

/// A session or a main session with its subagents, as the cards show it.
#[derive(Clone)]
pub(super) struct Shown {
    pub(super) tool: Tool,
    id: String,
    parent: Option<String>,
    name: String,
    model: String,
    tokens: Option<u128>,
    at: Option<i64>,
    pub(super) state: State,
    finished: bool,
    context: Option<Context>,
    cache_ends_ms: Option<i64>,
    /// The main session and its subagents, when it has any.
    members: Vec<Self>,
    /// When the state changes by itself.
    changes: Option<Duration>,
}

/// A session from the usage alone, without what its log says.
fn plain(facts: &Facts<'_>, session: &Session) -> HomeSession {
    let mut row = HomeSession::from_usage(session);
    row.title = row.title.filter(|_| facts.details.titles);
    row
}

/// The sessions of today and of this month and those without usage yet, the latest one first.
pub(super) fn sessions(facts: &Facts<'_>, now: DateTime<Utc>) -> Vec<Shown> {
    let details = &facts.details;
    let language = facts.compact.language;
    let recorded = if details.sessions.is_empty() {
        let today = facts.usage.snapshot.into_iter();
        let today = today.flat_map(|snapshot| &snapshot.sessions);
        let today = today.take(HOME_MAX_ROWS.into());
        Cow::Owned(today.map(|session| plain(facts, session)).collect())
    } else {
        Cow::Borrowed(details.sessions)
    };
    let rows =
        preview_rows(&recorded, &recorded, details.started, now, usize::MAX).map(|(row, state)| {
            let session = match row {
                PreviewRow::Recorded(session) => session,
                PreviewRow::BeforeUsage(id, process) => {
                    return Shown {
                        tool: process_tool(id),
                        id: id.to_owned(),
                        parent: None,
                        name: claude_process_title(language, id, process.source.title.as_deref()),
                        model: String::new(),
                        tokens: None,
                        at: Some(process.since_ms),
                        state,
                        finished: false,
                        context: None,
                        cache_ends_ms: None,
                        members: Vec::new(),
                        changes: process.expires_after(now.timestamp_millis()),
                    };
                }
            };
            Shown {
                tool: session.key.0,
                id: session.key.1.clone(),
                parent: session.parent.clone(),
                name: session_name(session),
                model: joined(&[
                    session.device_name.as_deref().unwrap_or_default(),
                    &model_line(language, session, details.aliases),
                ]),
                tokens: Some(session.tokens),
                at: session.last_active_ms,
                state,
                finished: session.finished(now),
                context: session.context(now),
                cache_ends_ms: session.cache_ends_ms(),
                members: Vec::new(),
                changes: session.settles_after(now),
            }
        });
    folded(rows.collect())
}

/// Puts the subagents into the session that started them.
fn folded(rows: Vec<Shown>) -> Vec<Shown> {
    let places: BTreeMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(place, row)| ((row.tool, row.id.as_str()), place))
        .collect();
    let root = |start: usize| {
        let mut place = start;
        for _ in 0..rows.len() {
            let parent = rows[place].parent.as_deref();
            match parent.and_then(|parent| places.get(&(rows[place].tool, parent))) {
                Some(&parent) => place = parent,
                None => return place,
            }
        }
        // They name each other.
        start
    };
    let roots: Vec<_> = (0..rows.len()).map(root).collect();
    let mut whole = rows.clone();
    for (place, row) in rows.iter().enumerate().filter(|(at, _)| roots[*at] != *at) {
        let main = &mut whole[roots[place]];
        if main.members.is_empty() {
            main.members.push(rows[roots[place]].clone());
        }
        main.members.push(row.clone());
        main.tokens = match (main.tokens, row.tokens) {
            (Some(own), Some(more)) => Some(own + more),
            (own, more) => own.or(more),
        };
        main.at = main.at.max(row.at);
        main.changes = [main.changes, row.changes].into_iter().flatten().min();
        if row.state == State::Running || main.state == State::Idle {
            main.state = row.state;
        }
    }
    let mut place = 0;
    whole.retain(|_| {
        place += 1;
        roots[place - 1] == place - 1
    });
    whole.sort_by_key(|row| Reverse(row.at));
    whole
}

/// Every active session, and the latest others up to the limit.
pub(super) fn recent(rows: &[Shown], limit: usize, running_only: bool) -> Vec<&Shown> {
    if running_only {
        let running = rows.iter().filter(|row| row.state == State::Running);
        return running.collect();
    }
    let active = rows.iter().filter(|row| row.state != State::Idle).count();
    let mut quiet = limit.saturating_sub(active);
    let fits = |row: &&Shown| {
        let fits = row.state != State::Idle || quiet > 0;
        quiet = quiet.saturating_sub(usize::from(row.state == State::Idle));
        fits
    };
    rows.iter().filter(fits).collect()
}

/// When the state of the first of these rows changes by itself.
pub(super) fn expiry<'a>(rows: impl IntoIterator<Item = &'a Shown>) -> Option<Instant> {
    let changes = rows.into_iter().filter_map(|row| row.changes).min()?;
    Instant::now().checked_add(changes)
}

pub(super) fn activity_counts<'a>(
    language: Language,
    rows: impl IntoIterator<Item = &'a Shown>,
) -> String {
    let mut running = 0;
    let mut waiting = 0;
    for row in rows {
        running += usize::from(row.state == State::Running);
        waiting += usize::from(row.state == State::Waiting);
    }
    let counts = [("{count} running", running), ("{count} waiting", waiting)];
    let counts = counts.map(|(label, count)| {
        if count == 0 {
            String::new()
        } else {
            language.fill(label, &[("count", &count)])
        }
    });
    joined(&counts)
}

/// Two rows for each session, and those of its subagents, which only show once it is open.
pub(super) fn session_rows<'a>(
    rows: impl IntoIterator<Item = &'a Shown>,
    marks: bool,
    compact: Compact,
    style: &Style,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for row in rows {
        lines.extend(session_lines(row, marks, compact, style));
        let Some(group) = lines.last().and_then(|line| line.opens.clone()) else {
            continue;
        };
        let members = row.members.iter();
        let members = members.flat_map(|row| session_lines(row, marks, compact, style));
        lines.extend(members.map(|line| Line {
            within: Some(group.clone()),
            ..line
        }));
    }
    lines
}

/// `marks` puts the logo of the tool in front, where sessions of several tools are together.
fn session_lines(row: &Shown, marks: bool, compact: Compact, style: &Style) -> [Line; 2] {
    let language = compact.language;
    let subagents = row.members.len().saturating_sub(1);
    let opens = (subagents > 0).then(|| format!("{} {}", row.tool.id(), row.id));
    let subagents = opens
        .as_ref()
        .map(|_| language.fill("{count} subagents", &[("count", &subagents)]));
    let about = joined(&[row.model.as_str(), subagents.as_deref().unwrap_or("")]);
    let gauge = row.context.map(|context| {
        let left = context.percent_left();
        let shown = if style.context_left { left } else { 100 - left };
        (shown, context_color(left, style.palette))
    });
    let tokens = row.tokens.map(|tokens| compact.count(tokens));
    [
        Line {
            mark: marks.then_some(Mark::Tool(row.tool)),
            state: Some((row.state, row.finished)),
            value: tokens.unwrap_or_else(|| "—".into()),
            opens: opens.clone(),
            ..row.name.clone().into()
        },
        Line {
            kind: Kind::Below,
            value: gauge.map_or_else(String::new, |(shown, _)| format!("{shown}%")),
            gauge,
            moment: row.at.map(|at| Moment::Used(at, row.state != State::Idle)),
            cache_ends_ms: row.cache_ends_ms.filter(|_| gauge.is_none()),
            opens,
            ..about.into()
        },
    ]
}

/// One section for each tool, in the order of its latest session.
pub(super) fn sessions_by_tool(rows: &[&Shown], compact: Compact, style: &Style) -> Vec<Line> {
    let mut lines = Vec::new();
    for tool in tools_of(rows.iter().copied()) {
        let own = || rows.iter().copied().filter(|row| row.tool == tool);
        lines.push(Line {
            mark: Some(Mark::Tool(tool)),
            ..Line::caption(tool.name().into(), activity_counts(compact.language, own()))
        });
        lines.extend(session_rows(own(), false, compact, style));
    }
    lines
}

pub(super) fn tools_of<'a>(rows: impl IntoIterator<Item = &'a Shown>) -> Vec<Tool> {
    let mut tools = Vec::new();
    for row in rows {
        if !tools.contains(&row.tool) {
            tools.push(row.tool);
        }
    }
    tools
}

pub(super) type Part = (Mark<'static>, String, u128, Color32);

pub(super) fn tool_parts(counts: ByTool<u128>, palette: Palette) -> Vec<Part> {
    let tools = Tool::ALL.into_iter().zip(counts);
    let part = |(tool, count): (Tool, _)| {
        let color = palette.tool_color(tool);
        (Mark::Tool(tool), tool.name().to_owned(), count, color)
    };
    tools.map(part).collect()
}

pub(super) fn model_parts(
    report: &ModelReport,
    aliases: &model_settings::Aliases,
    palette: Palette,
) -> Vec<Part> {
    combine_models(report, aliases)
        .into_iter()
        .map(|(name, row)| {
            let mark = model_mark(row.model, row.codex_only());
            (
                mark,
                name.to_owned(),
                row.tokens,
                palette.model_color(row.model),
            )
        })
        .collect()
}

/// Each part with its share, the largest first. A bar compares it with the largest.
pub(super) fn breakdown(mut parts: Vec<Part>, compact: Compact) -> Vec<Line> {
    parts.retain(|part| part.2 > 0);
    parts.sort_by_key(|part| Reverse(part.2));
    let total = parts.iter().map(|part| part.2).sum::<u128>();
    let top = parts.first().map_or(1, |part| part.2);
    let line = |(mark, name, count, color): Part| Line {
        kind: Kind::Part,
        mark: Some(mark),
        value: compact.count(count),
        note: format!("{}%", percent(count, total)),
        meter: Some(Meter {
            left: None,
            shown: (count as f64 / top as f64 * 100.0).max(2.0),
            color: Some(color),
            quiet: false,
        }),
        ..name.into()
    };
    parts.into_iter().map(line).collect()
}

/// The state, the rate in both units, its curve and its models, and when that changes.
pub(super) fn live_rate(
    facts: &Facts<'_>,
    unit: RateUnit,
    all_devices: bool,
) -> (&'static str, Vec<Line>, Option<Instant>) {
    if all_devices && facts.usage.others.is_some_and(|others| others.any()) {
        let history = facts.details.fleet_history;
        let sample = facts
            .fleet_rate
            .or_else(|| history.back().map(|(_, sample)| *sample));
        let Some(sample) = sample else {
            return ("Waiting for activity", vec![no_rate(unit)], None);
        };
        let value = |sample, rate_unit| match rate_unit {
            RateUnit::TokensPerSecond => facts.format_rate(Some(sample), false),
            RateUnit::TokensPerMinute => facts.format_rate(Some(sample), true),
        };
        let text = |sample, unit| {
            let (shown, suffix) = value(sample, unit);
            format!("{shown} {suffix}")
        };
        let samples: Vec<_> = history
            .iter()
            .map(|(at, sample)| {
                let number = match unit {
                    RateUnit::TokensPerSecond => sample.tokens_per_second,
                    RateUnit::TokensPerMinute => sample.tokens_per_minute,
                };
                (*at, number)
            })
            .collect();
        let (shown, suffix) = value(sample, unit);
        let rows = vec![Line {
            kind: Kind::Rate,
            value: format!("≈ {}", text(sample, unit.other())),
            note: suffix.into(),
            switches: true,
            curve: rate_chart::still(&samples),
            ..shown.into()
        }];
        return match facts.fleet_rate {
            Some(live) => ("Live", rows, Some(live.expires)),
            None => ("Idle", rows, None),
        };
    }
    let (rates, now) = (facts.details.rates, Instant::now());
    let Some(latest) = rates.latest(now) else {
        return ("Waiting for activity", vec![no_rate(unit)], None);
    };
    let read = |usage, unit: RateUnit| {
        let rate = facts.compact.rate(unit.of(usage));
        format!("{rate} {}", unit.label())
    };
    let history = rates.history(now);
    let history: Vec<_> = history.map(|(at, usage)| (at, unit.of(usage))).collect();
    let mut rows = vec![Line {
        kind: Kind::Rate,
        value: format!("≈ {}", read(latest.usage, unit.other())),
        note: unit.label().into(),
        switches: true,
        curve: rate_chart::still(&history),
        ..facts.compact.rate(unit.of(latest.usage)).into()
    }];
    let mut models = latest.models;
    models.sort_by(|a, b| unit.of(b.2).total_cmp(&unit.of(a.2)));
    let models = models.into_iter().map(|(tool, model, usage)| Line {
        mark: Some(Mark::Tool(tool)),
        value: read(usage, unit),
        ..model.to_owned().into()
    });
    rows.extend(models);
    let state = if latest.idle { "Idle" } else { "Live" };
    (state, rows, Some(latest.until))
}

fn no_rate(unit: RateUnit) -> Line {
    Line {
        kind: Kind::Rate,
        note: unit.label().into(),
        ..String::from("—").into()
    }
}

/// The share of the input from the cache, with one decimal.
pub(super) fn cache_rate(language: Language, read: Tokens) -> Option<String> {
    let [hit, miss] = cache_split(read);
    if read.cache_read == 0 && read.cache_write == 0 {
        return None;
    }
    let share = hit as f64 / (hit + miss).max(1) as f64 * 100.0;
    let text = |share: f64| language.decimal(format!("{share:.1}"));
    Some(if share > 0.0 && share < 0.1 {
        format!("<{}%", text(0.1))
    } else {
        format!("{}%", text(share))
    })
}

fn cache_split(read: Tokens) -> [u128; 2] {
    [
        read.cache_read.into(),
        u128::from(read.input) + u128::from(read.cache_write),
    ]
}

/// The share of today's input from the cache, and that of each session.
pub(super) fn cache(facts: &Facts<'_>, read: Tokens, rate: &str) -> Vec<Line> {
    let language = facts.compact.language;
    let [hit, miss] = cache_split(read);
    let share = hit as f64 / (hit + miss).max(1) as f64 * 100.0;
    let mut rows = vec![Line {
        kind: Kind::Figure,
        meter: Some(Meter {
            left: None,
            shown: share,
            color: None,
            quiet: false,
        }),
        ..rate.to_owned().into()
    }];
    for (name, count) in [("Hit", hit), ("Miss", miss)] {
        let text = language.phrase(name).to_owned();
        rows.push(Line {
            kind: Kind::Reading,
            value: facts.compact.steady_count(count),
            // The dot of the hits has the color of the bar.
            gauge: (name == "Hit").then_some((100, None)),
            ..text.into()
        });
    }
    let today = facts.usage.snapshot.into_iter();
    let today = today.flat_map(|snapshot| &snapshot.sessions);
    let mut today: Vec<_> = today
        .filter(|session| session.usage_available() && session.native_total.is_none())
        .filter_map(|session| Some((session, cache_rate(language, session.tokens)?)))
        .collect();
    if today.is_empty() {
        return rows;
    }
    today.sort_by_key(|(row, _)| Reverse(cache_split(row.tokens).into_iter().sum::<u128>()));
    let title = language.text(Text::Sessions).to_owned();
    rows.push(Line::section(title, today.len().to_string()));
    for (session, rate) in today.into_iter().take(6) {
        let mut known = facts.details.sessions.iter();
        let known = known.find(|row| row.key.0 == session.tool && row.key.1 == session.id);
        let name = known.map_or_else(|| session_name(&plain(facts, session)), session_name);
        let [hit, miss] = cache_split(session.tokens).map(|count| facts.compact.count(count));
        let [hits, misses] = ["Hit", "Miss"].map(|name| language.phrase(name));
        rows.extend([
            Line {
                mark: Some(Mark::Tool(session.tool)),
                value: rate,
                ..name.into()
            },
            Line {
                kind: Kind::Below,
                ..format!("{hits} {hit} · {misses} {miss}").into()
            },
        ]);
    }
    rows
}

/// The total to the token above its cost.
pub(super) fn total(language: Language, total: u128, cost: Option<String>) -> Line {
    Line {
        kind: Kind::Total,
        note: cost.unwrap_or_default(),
        ..language.count(total).into()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::items::tests::style;
    use super::super::items::{Cell, Item};
    use super::*;
    use crate::live_rate::{Counters, Tracker};
    use crate::session_activity::Live;
    use crate::usage::{ClaudeProcessSession, Snapshot};
    use crate::windows::limit_readings::Provider;
    use crate::windows::surface_facts::{Details, tests::with_facts};
    use chrono::TimeDelta;

    fn session(tool: Tool, id: &str, minutes: i64, live: Live) -> HomeSession {
        let at = Utc::now() - TimeDelta::minutes(minutes);
        let session = serde_json::json!({
            "tool": tool,
            "id": id,
            "last_active_ms": at.timestamp_millis(),
            "tokens": {"input": 1_000, "output": 0, "cache_read": 0, "cache_write": 0, "reasoning": 0},
            "models": {},
        });
        let session: Session = serde_json::from_value(session).unwrap();
        let mut row = HomeSession::fixture(&session, Default::default(), live);
        row.title = Some(format!("Title of {id}"));
        row.project = Some("alpha".into());
        row
    }

    fn copy(facts: &Facts<'_>) -> Snapshot {
        let snapshot = facts.usage.snapshot.unwrap();
        Snapshot {
            day: snapshot.day,
            total: snapshot.total,
            tools: snapshot.tools.clone(),
            sessions: snapshot.sessions.clone(),
        }
    }

    fn at_work(state: State) -> Live {
        Live {
            state,
            ..Live::default()
        }
    }

    fn read(item: Item, sessions: &[HomeSession]) -> Cell {
        with_facts(None, |facts| {
            let details = Details {
                sessions,
                ..facts.details
            };
            let facts = Facts { details, ..*facts };
            item.cell(&facts, &style(false, false), Utc::now()).0
        })
    }

    #[test]
    fn a_session_shows_its_title_state_model_age_and_context() {
        let context = Context {
            tokens: 150_000,
            window: 200_000,
        };
        let live = Live {
            context: Some(context),
            ..at_work(State::Waiting)
        };
        let mut waiting = session(Tool::Claude, "waits", 3, live);
        waiting.set_test_model("claude-opus-4-5");
        let quiet = session(Tool::Codex, "quiet", 90, Live::default());
        let rows = [waiting, quiet];
        let cell = read(Item::RECENT, &rows);
        assert_eq!(cell.note, "1 waiting");
        let [name, about, other, age] = cell.rows.as_slice() else {
            panic!("{:?}", cell.rows);
        };
        assert_eq!(name.whole(), "Title of waits · 1K");
        assert_eq!(name.state, Some((State::Waiting, false)));
        assert_eq!(name.mark, Some(Mark::Tool(Tool::Claude)));
        assert_eq!(about.kind, Kind::Below);
        assert!(about.whole().contains(" · 3m · "), "{about:?}");
        // The age follows the clock while the card stays as it is.
        let later = Utc::now() + TimeDelta::minutes(5);
        let label = about.label(Language::English, later);
        assert!(label.ends_with(" · 8m"), "{label}");
        let used = 100 - context.percent_left();
        assert_eq!(about.gauge.map(|gauge| gauge.0), Some(used));
        assert_eq!(about.value, format!("{used}%"));
        assert_eq!(other.state, Some((State::Idle, false)));
        assert!(age.whole() == "2h" && age.gauge.is_none(), "{age:?}");

        let mut left = style(false, false);
        left.context_left = true;
        let now = Utc::now();
        let shown = with_facts(None, |facts| {
            let details = Details {
                sessions: &rows,
                ..facts.details
            };
            let facts = Facts { details, ..*facts };
            Item::RECENT.cell(&facts, &left, now).0.rows[1]
                .value
                .clone()
        });
        assert_eq!(shown, format!("{}%", context.percent_left()));
    }

    #[test]
    fn subagents_fold_into_the_session_that_started_them() {
        let mut child = session(Tool::Codex, "child", 1, at_work(State::Running));
        child.parent = Some("main".into());
        let mut deeper = session(Tool::Codex, "deeper", 2, Live::default());
        deeper.parent = Some("child".into());
        // One whose main session is not in the list stays on its own.
        let mut lost = session(Tool::Codex, "lost", 50, Live::default());
        lost.parent = Some("gone".into());
        let main = session(Tool::Codex, "main", 40, Live::default());
        let cell = read(Item::RECENT, &[child, deeper, main, lost]);
        assert_eq!(cell.note, "1 running");
        let mut open = BTreeSet::new();
        let rows = cell.shown(false, &open);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].whole(), "Title of main · 3K");
        assert_eq!(rows[0].state, Some((State::Running, false)));
        assert!(rows[1].text.starts_with("2 subagents"));
        assert_eq!(rows[2].whole(), "Title of lost · 1K");
        assert!(rows[2].opens.is_none());
        // Open, it lists itself and its subagents with their own numbers.
        open.insert(rows[1].opens.clone().unwrap());
        let rows = cell.shown(false, &open);
        let names = rows
            .iter()
            .filter(|row| row.within.is_some() && row.state.is_some());
        let names: Vec<_> = names.map(|row| row.whole()).collect();
        let own = ["main", "child", "deeper"].map(|id| format!("Title of {id} · 1K"));
        assert_eq!(names, own);
        assert_eq!(rows[2].state, Some((State::Idle, false)));

        // Two that name each other stay two rows.
        let mut rows = ["a", "b"].map(|id| session(Tool::Codex, id, 40, Live::default()));
        (rows[0].parent, rows[1].parent) = (Some("b".into()), Some("a".into()));
        assert_eq!(read(Item::RECENT, &rows).rows.len(), 4);
    }

    #[test]
    fn active_sessions_stay_when_later_quiet_ones_fill_the_card() {
        let mut rows: Vec<_> = (0..8)
            .map(|minutes| {
                session(
                    Tool::Claude,
                    &format!("q{minutes}"),
                    minutes,
                    Live::default(),
                )
            })
            .collect();
        rows.push(session(Tool::Claude, "waits", 9, at_work(State::Waiting)));
        rows.push(session(Tool::Claude, "works", 9, at_work(State::Running)));
        let names = |running_only| {
            let item = Item::Sessions {
                running_only,
                by_tool: false,
                detail: super::super::items::Detail::None,
            };
            let rows = read(item, &rows).rows;
            let names = rows.iter().filter(|row| row.state.is_some());
            names.map(|row| row.text.clone()).collect::<Vec<_>>()
        };
        let shown = names(false);
        assert_eq!(shown.len(), 6);
        assert_eq!(shown[3], "Title of q3");
        assert!(
            shown[4..].iter().all(|name| !name.contains(" q")),
            "{shown:?}"
        );
        assert_eq!(names(true), ["Title of works"]);
    }

    #[test]
    fn a_session_starts_before_its_usage_and_titles_stay_hidden() {
        let now = Utc::now();
        let started = [(
            "early".to_owned(),
            ClaudeProcessSession::fixture(State::Running, now.timestamp_millis()),
        )]
        .into();
        let row = |titles| {
            with_facts(None, |facts| {
                let mut snapshot = copy(facts);
                snapshot.sessions.truncate(1);
                snapshot.sessions[0].metadata.title = Some("Secret plan".into());
                snapshot.sessions[0].tokens.cache_read = 180;
                let mut facts = Facts { ..*facts };
                facts.usage.snapshot = Some(&snapshot);
                (facts.details.started, facts.details.titles) = (&started, titles);
                let style = style(false, false);
                let read = |item: Item| {
                    let rows = item.cell(&facts, &style, now).0.rows;
                    rows.iter().map(Line::whole).collect::<Vec<_>>().join("|")
                };
                [Item::RECENT, Item::CacheHit].map(read)
            })
        };
        let [recent, cache] = row(true);
        assert!(
            recent.contains("Secret plan") && recent.contains(" · —"),
            "{recent}"
        );
        assert!(cache.contains("Secret plan"), "{cache}");
        for shown in row(false) {
            assert!(!shown.contains("Secret"), "{shown}");
        }
    }

    #[test]
    fn a_waiting_session_marks_the_ring_of_its_provider() {
        let rows = [
            session(Tool::Claude, "waits", 3, at_work(State::Waiting)),
            session(Tool::Codex, "works", 3, at_work(State::Running)),
        ];
        let marks = |provider| {
            let cell = read(Item::limits(provider), &rows);
            (cell.waiting, cell.running)
        };
        assert_eq!(marks(Provider::CLAUDE), (true, false));
        assert_eq!(marks(Provider::CODEX), (false, true));
    }

    #[test]
    fn the_provider_counts_waiting_sessions_after_folding_subagents() {
        let waiting = |id| session(Tool::Claude, id, 3, at_work(State::Waiting));
        let mut child = waiting("child");
        child.parent = Some("first".into());
        let rows = [
            waiting("first"),
            waiting("second"),
            child,
            session(Tool::Claude, "running", 3, at_work(State::Running)),
            session(Tool::Codex, "other", 3, at_work(State::Waiting)),
        ];
        let cell = read(Item::limits(Provider::CLAUDE), &rows);
        assert!(
            cell.rows
                .iter()
                .any(|row| row.whole() == "Sessions · 1 running · 2 waiting")
        );
    }

    #[test]
    fn the_cache_card_compares_the_sessions_of_today() {
        let cell = with_facts(None, |facts| {
            let mut snapshot = copy(facts);
            snapshot.sessions[0].tokens.cache_read = 180;
            snapshot.sessions[2].tokens.cache_read = 100;
            let mut facts = Facts { ..*facts };
            facts.usage.snapshot = Some(&snapshot);
            let style = style(false, false);
            Item::CacheHit.cell(&facts, &style, Utc::now()).0
        });
        let rows: Vec<_> = cell.rows.iter().map(Line::whole).collect();
        // The session with the most input comes first.
        assert_eq!(rows[3], "Sessions · 2");
        assert!(rows[4].starts_with("fixture-300 · 25.0%"), "{rows:?}");
        assert_eq!(rows[6..8], ["fixture-1 · 75.0%", "Hit 180 · Miss 60"]);
        assert_eq!(cell.rows[0].meter.unwrap().shown, 75.0);
    }

    #[test]
    fn the_live_rate_shows_its_state_units_curve_and_models() {
        let sample = |tokens| Counters {
            timed_tokens: tokens,
            total_duration_ms: tokens * 20,
            timed_output_tokens: tokens / 2,
        };
        let mut rates = Tracker::default();
        let now = Instant::now();
        let mut counters = crate::live_rate::ModelCounters::default();
        rates.observe(counters.clone(), now);
        for (tool, model, tokens) in [(Tool::Codex, "gpt-5.4", 100), (Tool::Claude, "opus", 300)] {
            counters.insert((tool, model.into()), sample(tokens));
        }
        rates.observe(counters, now);
        for per_minute in [false, true] {
            let cell = with_facts(None, |facts| {
                let details = Details {
                    rates: &rates,
                    ..facts.details
                };
                let facts = Facts { details, ..*facts };
                let item = Item::LiveRate {
                    per_minute,
                    all_devices: false,
                };
                item.cell(&facts, &style(false, false), Utc::now()).0
            });
            assert_eq!(cell.note, "Live");
            let units = ["tok/s", "TPM"].map(|unit| cell.rows[0].note == unit);
            assert_eq!(units, [!per_minute, per_minute]);
            assert!(cell.rows[0].value.starts_with("≈ ") && cell.rows[0].switches);
            assert!(!cell.rows[0].curve.is_empty());
            let models = &cell.rows[1..];
            assert_eq!(models.len(), 2);
            assert!(
                models
                    .iter()
                    .all(|row| !row.value.is_empty() && row.mark.is_some())
            );
        }
    }

    #[test]
    fn shares_and_bars_compare_the_parts() {
        let part = |name: &str, count| {
            (
                Mark::Tool(Tool::Codex),
                name.to_owned(),
                count,
                Color32::RED,
            )
        };
        let rows = vec![
            part("small", 1),
            part("none", 0),
            part("large", 300),
            part("middle", 99),
        ];
        let rows = breakdown(rows, Compact::default());
        let whole: Vec<_> = rows.iter().map(Line::whole).collect();
        assert_eq!(
            whole,
            ["large · 300 · 75%", "middle · 99 · 25%", "small · 1 · 0%"]
        );
        let bars: Vec<_> = rows.iter().map(|row| row.meter.unwrap().shown).collect();
        // The smallest one can still be seen.
        assert_eq!(bars, [100.0, 33.0, 2.0]);
    }
}
