//! The dashboard of this computer's own usage.

use super::draw::{DANGER, Event, Header, Look, MINT, bold, ink, pair, percent, plain};
use super::scan::SessionUse;
use super::screen::{Line, Style, cells, cut, middle, right};
use super::summary::{Period, Usage, model_name, tool_color};
use super::words::Word;
use chrono::{DateTime, Local};

/// What this computer's own usage and its way to the Hub look like now.
#[derive(Clone, Default)]
pub(super) struct AgentState {
    pub(super) usage: Option<Usage>,
    pub(super) events: Vec<Event>,
    pub(super) scan_failed: bool,
    pub(super) sync_failed: bool,
    pub(super) uploading: bool,
    /// Another program sends this usage, and this one starts after it.
    pub(super) waiting: bool,
    /// The time of the last upload, as in 14:05:09.
    pub(super) synced: Option<String>,
    pub(super) device: String,
    pub(super) host: String,
}

impl AgentState {
    pub(super) fn problem(&self, look: &Look) -> Option<&'static str> {
        let word = match (self.scan_failed, self.sync_failed) {
            (true, _) => Word::ScanFailed,
            (_, true) => Word::SyncFailed,
            _ => return None,
        };
        Some(look.say(word))
    }

    pub(super) fn working(&self, look: &Look) -> &'static str {
        if self.waiting {
            return look.say(Word::Waiting);
        }
        look.say(match (self.uploading, &self.synced) {
            (true, _) => Word::Syncing,
            (false, Some(_)) => Word::Synced,
            (false, None) => Word::Scanning,
        })
    }

    /// The hour and minute of the last upload.
    pub(super) fn minute(&self) -> Option<&str> {
        self.synced.as_deref()?.get(..5)
    }

    fn status(&self, look: &Look, wide: bool) -> Line {
        let time = self.minute().filter(|_| wide);
        match (self.problem(look), time) {
            (Some(problem), time) => {
                let time = time.map_or_else(String::new, |time| {
                    format!(" · {}", Word::LastTime.with(look.language, time))
                });
                Line::new(&format!("! {problem}{time}"), Style::ink(DANGER).bold())
            }
            (None, Some(time)) if !self.uploading => {
                ink(&format!("● {} {time}", self.working(look)), MINT)
            }
            (None, _) => ink(&format!("● {}", self.working(look)), MINT),
        }
    }
}

const PERIODS: [Word; 3] = [Word::Today, Word::Month, Word::Total];

/// Draws the dashboard. `views` says that the Hub's is one key away.
pub(super) fn draw(
    look: &Look,
    state: &AgentState,
    tab: usize,
    views: bool,
    (columns, rows): (usize, usize),
) -> Vec<Line> {
    let usage = state.usage.as_ref();
    let period = usage.map(|usage| &usage.periods[tab]);
    if columns < 38 || rows < 9 {
        return small(look, state, tab, period, columns);
    }
    let panels = columns >= 60 && rows >= 15;
    let width = (columns - if panels { 2 } else { 4 }).min(120);
    let wide = width >= 58;
    let empty = look.say(match (state.scan_failed, usage) {
        _ if state.waiting => Word::SentElsewhere,
        (true, None) => Word::ScanFailed,
        (_, None) => Word::ReadingUsage,
        _ => Word::NoUsage,
    });
    let plan = panels.then(|| {
        let trend = usage.and_then(|usage| usage.trend.as_ref());
        (
            Plan::new(rows, period, trend.is_some(), state.events.len()),
            trend,
        )
    });
    let chart = plan.as_ref().is_some_and(|(plan, _)| plan.chart > 0);
    let mut keys = Vec::new();
    if views {
        keys.push(("tab", look.say(Word::Hub)));
    }
    keys.push(("← →", look.say(Word::Period)));
    if chart {
        keys.push(("c", look.say(Word::Chart)));
    }
    if panels {
        keys.push(("b", look.say(Word::Frame)));
    }
    let left = look.muted(&format!("{} → {}", state.device, state.host));
    let header = Header {
        role: look.say(Word::Agent),
        views: views.then_some(1),
        tab: panels.then_some(tab),
        status: state.status(look, wide),
        short: state.status(look, false),
    };
    let Some((plan, trend)) = plan else {
        let footer = look.footer(width, left, &keys);
        let top = look.header(width, &header);
        let body = compact(look, state, tab, period, empty, width, rows);
        let lines = [top].into_iter().chain(body).chain([footer]);
        return lines
            .map(|line| Line::default().space(2).then(line))
            .collect();
    };

    let mut body = Vec::new();
    let mut total = usage_lines(look, period, empty, width - 4);
    if let (true, Some(trend)) = (plan.chart > 0, trend) {
        total.extend(look.trend(trend, tab, width - 4, plan.chart));
    }
    let title = look.heading(look.say(Word::TotalTokens), true);
    body.extend(look.panel(title, "", width, total));
    if let Some(period) = period.filter(|_| plan.ranks > 0) {
        let ranks =
            |title, items: &[_], half| look.ranks(title, items, period.total, half, plan.ranks);
        body.extend(pair(
            width,
            |half| ranks(Word::AiTools, &period.tools, half),
            |half| ranks(Word::Models, &period.models, half),
        ));
    }
    if let Some(period) = period.filter(|_| plan.sessions > 0) {
        let rows = &period.sessions[..plan.sessions];
        body.extend(sessions(look, rows, width, plan.expanded));
    }
    if plan.log > 0 {
        let title = look.heading(look.say(Word::Activity), false);
        body.extend(look.panel(title, "", width, look.events(&state.events, plan.log, true)));
    }
    if plan.lines > 0 {
        let events = look.events(&state.events, plan.lines, true);
        body.extend(
            events
                .into_iter()
                .map(|line| Line::default().space(2).then(line)),
        );
    }
    let inner = |line| Line::default().space(2).then(line);
    let mut lines = vec![inner(look.header(width - 4, &header))];
    if plan.gap {
        lines.push(Line::default());
    }
    lines.extend(body);
    lines.push(inner(look.footer(width - 4, left, &keys)));
    lines
        .into_iter()
        .map(|line| Line::default().space(1).then(line))
        .collect()
}

fn small(
    look: &Look,
    state: &AgentState,
    tab: usize,
    period: Option<&Period>,
    columns: usize,
) -> Vec<Line> {
    let total = period.map_or_else(String::new, |period| look.compact(period.total));
    let tokens = Word::CountTokens.with(look.language, &total);
    let resize = Word::Resize.with(look.language, "38×9");
    vec![
        state.status(look, false).fill(columns),
        match period {
            Some(_) => plain(&cut(
                &format!("{}  {tokens}", look.say(PERIODS[tab])),
                columns,
            )),
            None => plain(&cut("Σ Token Monitor", columns)),
        },
        look.muted(&cut(
            &format!("{resize} · q {}", look.say(Word::Quit)),
            columns,
        )),
    ]
}

/// Which parts get how many rows. The figures and a short ranking come first, then the chart,
/// the latest sessions and what happened share the rest.
#[derive(Default)]
struct Plan {
    gap: bool,
    chart: usize,
    ranks: usize,
    sessions: usize,
    expanded: bool,
    /// Events in a box of their own, or as bare lines.
    log: usize,
    lines: usize,
}

impl Plan {
    fn new(rows: usize, period: Option<&Period>, trend: bool, events: usize) -> Self {
        let used = period.is_some_and(|period| period.total > 0);
        let mut left = (rows - 3).saturating_sub(if used { 5 } else { 3 });
        let mut take = |cost: usize, wanted: bool| {
            let fits = wanted && left >= cost;
            if fits {
                left -= cost;
            }
            fits
        };
        let (ranked, sessions) = period.filter(|_| used).map_or((0, 0), |period| {
            (
                period.tools.len().max(period.models.len()),
                period.sessions.len(),
            )
        });
        let log = events.min(3);
        let mut plan = Self::default();
        if take(ranked.min(3) + 2, ranked > 0) {
            plan.ranks = ranked.min(3);
        }
        plan.gap = take(1, !trend || rows >= 28);
        if take(1, log > 0) {
            plan.lines = 1;
        }
        if take(5, trend) {
            plan.chart = 3;
        }
        if take(sessions.min(2) + 2, sessions > 0) {
            plan.sessions = sessions.min(2);
        }
        while plan.chart > 0 && plan.chart < 7 && take(1, true) {
            plan.chart += 1;
        }
        while plan.sessions > 0 && plan.sessions < sessions && take(1, true) {
            plan.sessions += 1;
        }
        if plan.lines > 0 && take(log + 1, true) {
            plan.lines = 0;
            plan.log = log;
        }
        while plan.lines > 0 && plan.lines < log && take(1, true) {
            plan.lines += 1;
        }
        plan.expanded = plan.sessions > 0 && take(plan.sessions, true);
        while plan.ranks > 0 && plan.ranks < ranked.min(5) && take(1, true) {
            plan.ranks += 1;
        }
        while plan.chart > 0 && plan.chart < 10 && take(1, true) {
            plan.chart += 1;
        }
        plan
    }
}

fn duration(ms: u64) -> String {
    let minutes = (ms + 30_000) / 60_000;
    if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    }
}

/// The total with what belongs to it. The names go first when there is little room, and then the
/// figures at the end.
fn usage_lines(look: &Look, period: Option<&Period>, empty: &str, width: usize) -> Vec<Line> {
    let Some(period) = period.filter(|period| period.total > 0) else {
        return vec![look.muted(&cut(empty, width))];
    };
    let exact = look.number(period.total);
    let facts = [
        Some((Word::Cost, look.cost(period.cost, period.unpriced))),
        period
            .messages
            .map(|count| (Word::Messages, look.number(count))),
        period
            .active_ms
            .map(|time| (Word::ActiveTime, duration(time))),
    ];
    let facts: Vec<_> = facts.into_iter().flatten().collect();
    let line = |count: usize, named: bool| {
        let mut line = Line::default();
        for (index, (name, value)) in facts.iter().take(count).enumerate() {
            line = line.space(if index > 0 { 3 } else { 0 });
            if named {
                line = line.then(look.muted(&format!("{} ", look.say(*name))));
            }
            line = line.and(value, Style::PLAIN);
        }
        line
    };
    let room = width.saturating_sub(cells(&exact) + 2);
    let all = facts.len();
    let tries = (1..=all).rev().map(|count| line(count, true));
    let end = tries
        .chain([line(1, false)])
        .find(|line| line.width() <= room)
        .unwrap_or_default();
    let brief = format!("  ≈ {}", look.compact(period.total));
    let mut start = bold(&exact);
    if period.total >= 1_000 && end.width() + cells(&brief) <= room {
        start = start.then(look.muted(&brief));
    }
    let mut lines = vec![start.beside(end, width)];
    lines.extend(look.anatomy(period, width));
    lines
}

/// The latest sessions, with every figure in a column of its own.
fn sessions(look: &Look, rows: &[SessionUse], width: usize, expanded: bool) -> Vec<Line> {
    let inner = width - 4;
    let today = Local::now().date_naive();
    struct Row {
        name: Line,
        model: String,
        /// The time, then whatever else is known.
        details: Vec<String>,
        tokens: String,
        cost: String,
    }
    let rows: Vec<_> = rows
        .iter()
        .map(|row| {
            let time = DateTime::from_timestamp_millis(row.last_ms).map(|time| {
                let time = time.with_timezone(&Local);
                let clock = time.format("%H:%M");
                if time.date_naive() == today {
                    clock.to_string()
                } else {
                    format!("{} {clock}", look.language.short_date(time.date_naive()))
                }
            });
            let calls = row
                .calls
                .filter(|&calls| calls > 0)
                .map(|calls| match calls {
                    1 => look.say(Word::OneCall).to_owned(),
                    _ => Word::CountCalls.with(look.language, &look.number(calls)),
                });
            let cache = row.tokens.cache_read + row.tokens.cache_write;
            let hit = (cache > 0).then(|| {
                let hit = percent(row.tokens.cache_read, cache + row.tokens.input);
                let hit = if row.tokens.cache_read == 0 {
                    "0%".to_owned()
                } else {
                    hit
                };
                Word::CacheShare.with(look.language, &hit)
            });
            let more = match row.models {
                0 | 1 => String::new(),
                models => format!(" +{}", models - 1),
            };
            Row {
                name: look
                    .swatch(tool_color(row.tool))
                    .and(&cut(row.tool.name(), 14), Style::PLAIN),
                model: model_name(&row.model) + &more,
                details: vec![
                    time.unwrap_or_default(),
                    calls.unwrap_or_default(),
                    hit.unwrap_or_default(),
                    row.rate()
                        .map(|rate| format!("{} tok/s", look.number(rate)))
                        .unwrap_or_default(),
                ],
                tokens: look.number(row.tokens.total()),
                cost: look.cost(Some(row.cost), row.unpriced),
            }
        })
        .collect();
    let widest = |width: fn(&Row) -> usize| rows.iter().map(width).max().unwrap_or(0);
    let name = widest(|row| row.name.width()) + 2;
    let tokens = widest(|row| cells(&row.tokens)) + 2;
    let cost = widest(|row| cells(&row.cost)) + 2;
    let mut body = Vec::new();
    if expanded {
        for row in rows {
            let mut detail = String::from("  ");
            for part in row.details.iter().filter(|part| !part.is_empty()) {
                let part = if detail.trim().is_empty() {
                    part.clone()
                } else {
                    format!(" · {part}")
                };
                if cells(&detail) + cells(&part) + cost <= inner {
                    detail += &part;
                }
            }
            let figures = bold(&row.tokens);
            let room = inner.saturating_sub(name + figures.width() + 1);
            let model = Line::new(&middle(&row.model, room), look.secondary());
            body.push(row.name.fill(name).then(model).beside(figures, inner));
            body.push(look.muted(&detail).beside(look.muted(&row.cost), inner));
        }
    } else {
        let model = widest(|row| cells(&row.model)).min(24);
        let mut room = inner.saturating_sub(name + model + 1 + tokens + cost);
        let mut sizes = Vec::new();
        for part in 0..4 {
            let length = rows.iter().map(|row| cells(&row.details[part])).max();
            let size = length
                .filter(|&length| length > 0)
                .map_or(0, |size| size + 2);
            if part > 0 && size > room {
                break;
            }
            sizes.push(size);
            room = room.saturating_sub(size);
        }
        for row in rows {
            let mut end = Line::default();
            for (part, size) in row.details.iter().zip(&sizes) {
                end = end.then(look.muted(&right(part, *size)));
            }
            let end = end
                .and(&right(&row.tokens, tokens), Style::PLAIN)
                .then(look.muted(&right(&row.cost, cost)));
            let room = inner.saturating_sub(name + end.width());
            let model = Line::new(&middle(&row.model, room), look.secondary());
            body.push(row.name.fill(name).then(model).beside(end, inner));
        }
    }
    let title = look.heading(look.say(Word::Sessions), false);
    look.panel(title, look.say(Word::Latest), width, body)
}

/// Without boxes, for a narrow or low terminal.
fn compact(
    look: &Look,
    state: &AgentState,
    tab: usize,
    period: Option<&Period>,
    empty: &str,
    width: usize,
    rows: usize,
) -> Vec<Line> {
    let wide = width >= 58;
    let (roomy, spaced) = (rows >= 17, rows >= 14);
    let models = period.filter(|period| rows >= 11 && !period.models.is_empty());
    let mut lines = Vec::new();
    let gap = |lines: &mut Vec<Line>, wanted: bool| {
        if wanted {
            lines.push(Line::default());
        }
    };
    gap(&mut lines, roomy);
    let cost = period.map_or_else(
        || "—".to_owned(),
        |period| look.cost(period.cost, period.unpriced),
    );
    let name = look.muted(&format!("{}  ", look.say(PERIODS[tab])));
    let total = |total: &str| {
        let tokens = Word::CountTokens.with(look.language, total);
        name.clone().and(&tokens, Style::BOLD)
    };
    let exact = period.map_or_else(|| "—".to_owned(), |period| look.number(period.total));
    let mut head = total(&exact);
    if let Some(period) = period.filter(|_| head.width() + cells(&cost) + 2 > width) {
        head = total(&look.compact(period.total));
    }
    lines.push(head.beside(look.muted(&cost), width));
    match period.filter(|period| !period.tools.is_empty()) {
        Some(period) => lines.extend(look.mix(period, width)),
        None => lines.extend([look.muted(&cut(empty, width)), Line::default()]),
    }
    gap(&mut lines, spaced);
    if let Some(period) = models {
        let end = |tokens: &str, share: &str| {
            look.muted(&right(tokens, 13))
                .then(look.muted(&right(share, 9)))
        };
        let head = end(look.say(Word::Tokens), look.say(Word::Share));
        lines.push(look.muted(look.say(Word::Models)).beside(head, width));
        for model in period.models.iter().take(2) {
            let tokens = if wide {
                look.number(model.tokens)
            } else {
                look.compact(model.tokens)
            };
            let share = percent(model.tokens, period.total);
            let end = plain(&right(&tokens, 13)).then(look.muted(&right(&share, 9)));
            let room = width.saturating_sub(end.width() + 1);
            lines.push(plain(&middle(&model.label, room)).beside(end, width));
        }
        gap(&mut lines, spaced);
    }
    if roomy {
        lines.push(look.muted(look.say(Word::Activity)));
    }
    let recent = if models.is_none() || rows >= 12 { 3 } else { 2 };
    lines.extend(look.events(&state.events, recent, wide));
    gap(&mut lines, roomy);
    lines
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::draw::LOOK;
    use super::super::screen::Colors;
    use super::super::summary::{Share, Trend};
    use super::*;
    use crate::language::Language;
    use crate::scanner_report::{Counters, Tokens, Tool};

    pub(in crate::agent) fn text(lines: &[Line]) -> String {
        let lines = lines.iter().map(|line| line.text().trim_end().to_owned());
        lines.collect::<Vec<_>>().join("\n")
    }

    fn share(label: &str, tokens: u64, color: Option<u32>) -> Share {
        Share {
            id: Some(label.into()),
            label: label.into(),
            tokens,
            color,
        }
    }

    pub(in crate::agent) fn state() -> AgentState {
        let session = |tool, model: &str, tokens| SessionUse {
            tool,
            model: model.into(),
            models: 2,
            last_ms: Local::now().timestamp_millis(),
            tokens: Tokens {
                input: tokens,
                cache_read: tokens * 3,
                ..Tokens::default()
            },
            cost: 1.25,
            unpriced: 0,
            calls: Some(12),
            timed: Counters {
                timed_tokens: 4_000,
                timed_output_tokens: 2_000,
                total_duration_ms: 20_000,
            },
        };
        let period = Period {
            total: 12_345_678,
            cost: Some(98.76),
            unpriced: 5,
            parts: [2_000_000, 9_000_000, 345_678, 1_000_000, 0],
            messages: Some(1_234),
            active_ms: Some(3_725_000),
            tools: vec![
                share("Codex", 8_000_000, Some(0x49a3b0)),
                share("Claude", 4_000_000, Some(0xcc7c5e)),
                share(
                    "生成されたとても長い名前のコーディングツール",
                    345_678,
                    None,
                ),
            ],
            models: vec![
                share("GPT-5.4", 8_000_000, Some(0x49a3b0)),
                share("Claude Sonnet 4.6", 4_345_678, Some(0xcc7c5e)),
            ],
            sessions: vec![
                session(Tool::Codex, "gpt-5.4", 100_000),
                session(Tool::Claude, "claude-sonnet-4-6", 1_234),
                session(Tool::Copilot, "生成されたとても長い名前のモデル", 77),
            ],
        };
        let event = |mark, text: &str| Event {
            time: "14:05:09".into(),
            mark,
            color: Some(MINT),
            text: text.into(),
        };
        AgentState {
            usage: Some(Usage {
                day: Local::now().date_naive(),
                periods: [period.clone(), period, Period::default()],
                trend: Some(Trend {
                    days: std::array::from_fn(|day| day as u64 * 1_000),
                    months: std::array::from_fn(|month| 12 - month as u64),
                    end: "2026-12-24".parse().unwrap(),
                }),
            }),
            events: vec![
                event("✓", "Sent to the Hub"),
                event("↑", "Codex  +12,480 tokens"),
            ],
            synced: Some("14:05:09".into()),
            device: "生成端末".into(),
            host: "192.168.100.100:17324".into(),
            ..AgentState::default()
        }
    }

    #[test]
    fn every_size_and_language_fits_and_ends_with_the_way_out() {
        let full = state();
        let states = [
            AgentState::default(),
            AgentState {
                scan_failed: true,
                sync_failed: true,
                ..full.clone()
            },
            AgentState {
                waiting: true,
                ..AgentState::default()
            },
            full,
        ];
        for (index, state) in states.iter().enumerate() {
            for language in Language::CHOICES {
                for (framed, simple) in [(true, false), (false, true)] {
                    let look = Look {
                        language,
                        framed,
                        simple,
                        ..LOOK
                    };
                    for columns in [12, 38, 42, 59, 60, 62, 80, 104, 200] {
                        for rows in [3, 9, 10, 11, 12, 14, 15, 17, 18, 20, 24, 30, 45, 60] {
                            for tab in 0..3 {
                                let size = (columns, rows);
                                let lines = draw(&look, state, tab, tab == 1, size);
                                let case = format!("{index} {language:?} {size:?} {tab}");
                                assert!(lines.len() < rows.max(4), "{case}: {}", lines.len());
                                let widest = lines.iter().map(Line::width).max();
                                assert!(widest <= Some(columns), "{case}\n{}", text(&lines));
                                let quit = format!("q {}", Word::Quit.of(language));
                                let last = lines.last().unwrap().text();
                                assert!(
                                    columns < 38 || last.trim_end().ends_with(&quit),
                                    "{case}: {last}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_large_terminal_shows_everything_that_is_known() {
        let lines = draw(&LOOK, &state(), 0, false, (104, 44));
        let shown = text(&lines);
        for part in [
            "Σ Token Monitor  Agent",
            "● Synced 14:05",
            "12,345,678  ≈ 12.3M",
            "Cost $98.76 + ?   Messages 1,234   Active 1h 2m",
            "Cache hit 79%",
            "Last 30 days",
            "Avg 14.5K/day    Peak 29K",
            "■ Codex",
            "8M  65%",
            "Claude Sonnet 4.6",
            "12 calls · 75% cache · 100 tok/s",
            "GPT-5.4 +1",
            "Codex  +12,480 tokens",
            "生成端末 → 192.168.100.100:17324",
            "b frame   c chart   ← → period   q quit",
        ] {
            assert!(shown.contains(part), "{part}\n{shown}");
        }
        // Nothing moves when the frame goes.
        let bare = Look {
            framed: false,
            ..LOOK
        };
        let bare = draw(&bare, &state(), 0, false, (104, 44));
        assert_eq!(bare.len(), lines.len());
        let at = |lines: &[Line]| {
            let line = lines
                .iter()
                .position(|line| line.text().contains("GPT-5.4 +1"));
            let line = line.unwrap();
            (
                line,
                cells(lines[line].text().split("GPT-5.4").next().unwrap()),
            )
        };
        assert_eq!(at(&bare), at(&lines));
        assert!(!text(&bare).contains(['─', '│', '╭']));
    }

    #[test]
    fn figures_line_up_beside_wide_names() {
        let lines = draw(&LOOK, &state(), 0, false, (104, 24));
        let ends = |part: &str| {
            let line = lines
                .iter()
                .map(Line::text)
                .find(|line| line.contains(part));
            let line = line.unwrap();
            cells(line.split_once(part).unwrap().0) + cells(part)
        };
        assert_eq!(ends("400,000"), ends("4,936"));
        assert_eq!(ends(" 65%"), ends(" 32%"));
    }

    #[test]
    fn without_color_the_selection_still_shows() {
        let look = Look {
            colors: Colors::None,
            ..LOOK
        };
        let lines = draw(&look, &state(), 1, true, (104, 30));
        let parts = lines[0].parts();
        let style = |name: &str| {
            parts
                .iter()
                .find(|(text, _)| text.trim() == name)
                .unwrap()
                .1
        };
        assert!(style("This device").inverse && !style("Hub").inverse);
        assert!(style("Month").bold && style("Today").dim);
    }
}
