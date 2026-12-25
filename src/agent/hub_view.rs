//! The dashboard of a Hub with the usage of every device.

use super::agent_view::AgentState;
use super::draw::{DANGER, Event, Header, Look, MINT, ROW_BACK, bold, ink, pair, percent, plain};
use super::screen::{Line, Style, cells, cut, middle, right};
use super::summary::{Device, Fleet, Period, Status};
use super::words::Word;
use chrono::{DateTime, Utc};

pub(super) struct HubState {
    pub(super) fleet: Fleet,
    pub(super) events: Vec<Event>,
    /// Where it listens, as in 127.0.0.1:17324.
    pub(super) address: String,
    /// The ID of this computer, if it adds its own usage.
    pub(super) local: Option<String>,
}

/// The selection follows the device, so an upload can't move it to another one.
pub(super) fn selected<'a>(
    fleet: &'a Fleet,
    tab: usize,
    selection: Option<&str>,
) -> (Vec<&'a Device>, usize) {
    let devices = fleet.ordered(tab);
    let index = devices
        .iter()
        .position(|device| Some(device.id.as_str()) == selection);
    (devices, index.unwrap_or(0))
}

fn mark(look: &Look, status: Status) -> (&'static str, Style, Word) {
    match status {
        Status::Live => ("●", Style::ink(MINT), Word::Live),
        Status::Idle if look.simple => ("•", look.secondary(), Word::Idle),
        Status::Idle => ("◐", look.secondary(), Word::Idle),
        Status::Offline => ("○", look.faint(), Word::Offline),
    }
}

fn ago(look: &Look, time: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(time) = time else {
        return "—".to_owned();
    };
    let minutes = (now - time).num_minutes().max(0);
    let (word, count) = match minutes {
        0 => return look.say(Word::Now).to_owned(),
        1..60 => (Word::MinutesAgo, minutes),
        60..1440 => (Word::HoursAgo, minutes / 60),
        _ => (Word::DaysAgo, minutes / 1440),
    };
    word.with(look.language, &count.to_string())
}

/// What to draw besides the state: the period, the selected device and the time.
pub(super) struct Shown<'a> {
    pub(super) tab: usize,
    pub(super) selection: Option<&'a str>,
    pub(super) now: DateTime<Utc>,
}

/// Draws the dashboard. `agent` is there when this computer adds its own usage.
pub(super) fn draw(
    look: &Look,
    state: &HubState,
    agent: Option<&AgentState>,
    shown: &Shown,
    (columns, rows): (usize, usize),
) -> Vec<Line> {
    let tab = shown.tab;
    let fleet = &state.fleet;
    let period = &fleet.periods[tab];
    let (devices, index) = selected(fleet, tab, shown.selection);
    if columns < 38 || rows < 10 {
        let resize = Word::Resize.with(look.language, "38×10");
        let count = format!(
            "{} · {} {}",
            look.say(Word::Hub),
            look.say(Word::Devices),
            devices.len()
        );
        let quit = look.say(Word::Quit);
        return vec![
            bold(&cut(&count, columns)),
            look.muted(&cut(&format!("{resize} · q {quit}"), columns)),
        ];
    }
    let panels = columns >= 60 && rows >= 15;
    let width = (columns - if panels { 2 } else { 4 }).min(120);
    let trend = fleet.trend.as_ref();
    let plan = Plan::new(rows, period, devices.len(), trend.is_some());
    let mut keys = Vec::new();
    if agent.is_some() {
        keys.push(("tab", look.say(Word::ThisDevice)));
    }
    if devices.len() > 1 {
        keys.push(("↑ ↓", look.say(Word::Select)));
    }
    keys.push(("← →", look.say(Word::Period)));
    if panels && plan.chart > 0 {
        keys.push(("c", look.say(Word::Chart)));
    }
    if panels {
        keys.push(("b", look.say(Word::Frame)));
    }
    let left = match agent {
        None => look.muted(look.say(Word::SecretRequired)),
        Some(agent) => {
            let name = look.muted(&format!("{} ", look.say(Word::ThisDevice)));
            match (agent.problem(look), agent.minute()) {
                (Some(problem), _) => name.then(ink(&format!("! {problem}"), DANGER)),
                (None, Some(time)) if !agent.uploading => {
                    let synced = look.say(Word::Synced).to_lowercase();
                    name.then(ink(&format!("● {synced} {time}"), MINT))
                }
                _ => name.then(ink(&format!("● {}", agent.working(look)), MINT)),
            }
        }
    };
    let listening = Word::ListeningOn.with(look.language, &state.address);
    let header = Header {
        role: look.say(Word::Hub),
        views: agent.map(|_| 0),
        tab: panels.then_some(tab),
        status: ink(&format!("● {listening}"), MINT),
        short: ink(&format!("● {}", state.address), MINT),
    };
    if !panels {
        let footer = look.footer(width, left, &keys);
        let top = look.header(width, &header);
        let list = compact(look, period, shown, &devices, index, width, rows);
        let lines = [top].into_iter().chain(list).chain([footer]);
        return lines
            .map(|line| Line::default().space(2).then(line))
            .collect();
    }

    let inner = |line| Line::default().space(2).then(line);
    let mut lines = vec![inner(look.header(width - 4, &header))];
    if plan.gap {
        lines.push(Line::default());
    }
    let mut total = vec![counts(look, period, &devices, width - 4)];
    if plan.full {
        total.extend(look.mix(period, width - 4));
    }
    if let (true, Some(trend)) = (plan.chart > 0, trend) {
        total.extend(look.trend(trend, tab, width - 4, plan.chart));
    }
    let title = look.heading(look.say(Word::AllDevices), true);
    lines.extend(look.panel(title, "", width, total));
    lines.extend(table(
        look,
        state,
        (shown, period.total),
        &devices,
        index,
        width,
        plan.visible,
    ));
    if let (true, Some(device)) = (plan.detail, devices.get(index)) {
        let events = |half| {
            let title = look.heading(look.say(Word::Activity), false);
            look.panel(title, "", half, look.events(&state.events, 3, half >= 44))
        };
        lines.extend(pair(
            width,
            |half| detail(look, device, shown, half),
            events,
        ));
    }
    lines.push(inner(look.footer(width - 4, left, &keys)));
    lines
        .into_iter()
        .map(|line| Line::default().space(1).then(line))
        .collect()
}

/// The table of devices is what the page is for. The other parts give up their rows first.
struct Plan {
    gap: bool,
    full: bool,
    detail: bool,
    visible: usize,
    chart: usize,
}

impl Plan {
    fn new(rows: usize, period: &Period, devices: usize, trend: bool) -> Self {
        let want = if devices == 0 { 2 } else { devices };
        let table = if devices == 0 { 2 } else { 3 };
        let gap = rows >= 18;
        let mut left = rows.saturating_sub(3 + usize::from(gap));
        let full = period.total > 0 && left >= 8 + want.min(4);
        left = left.saturating_sub(if full { 5 } else { 3 });
        let detail = devices > 0 && left >= 8 + want.min(4);
        if detail {
            left -= 5;
        }
        let visible = left.saturating_sub(table).min(want).max(1);
        left = left.saturating_sub(visible + table);
        let chart = if devices > 0 && trend && left >= 5 {
            (left - 2).min(9)
        } else {
            0
        };
        Self {
            gap,
            full,
            detail,
            visible,
            chart,
        }
    }
}

/// The tokens and cost of all devices, how many there are, and how many are live, idle or offline.
fn counts(look: &Look, period: &Period, devices: &[&Device], width: usize) -> Line {
    let total = look.number(period.total);
    let tokens = Word::CountTokens.with(look.language, "");
    let mut start = bold(&total).then(look.muted(&tokens));
    if width >= 44 {
        let cost = look.cost(period.cost, period.unpriced);
        start = start.then(look.muted("  ·  ")).and(&cost, Style::PLAIN);
    }
    let end = |named: bool| {
        let mut line = Line::default();
        if named {
            let count = devices.len().to_string();
            let text = match devices.len() {
                1 => look.say(Word::OneDevice).to_owned(),
                _ => Word::CountDevices.with(look.language, &count),
            };
            let (before, after) = text.split_once(&count).unwrap_or(("", &text));
            line = look
                .muted(before)
                .and(&count, Style::PLAIN)
                .then(look.muted(after));
        }
        for status in [Status::Live, Status::Idle, Status::Offline] {
            let count = devices.iter().filter(|device| device.status == status);
            let count = count.count();
            if count == 0 {
                continue;
            }
            let (glyph, style, word) = mark(look, status);
            let space = if line.width() > 0 { 3 } else { 0 };
            line = line
                .space(space)
                .and(&format!("{glyph} "), style)
                .and(&count.to_string(), Style::PLAIN);
            if named {
                let word = look.say(word).to_lowercase();
                line = line.then(look.muted(&format!(" {word}")));
            }
        }
        line
    };
    let named = end(true);
    let end = if start.width() + 2 + named.width() <= width {
        named
    } else {
        end(false)
    };
    start.beside(end, width)
}

/// The first row to show, so that the selected one is in view.
fn first(devices: usize, count: usize, index: usize) -> usize {
    index
        .saturating_sub(count / 2)
        .min(devices.saturating_sub(count))
}

fn active(look: &Look, on: bool) -> (Line, Style, Option<u32>) {
    if !on {
        return (Line::default().space(2), Style::PLAIN, None);
    }
    let style = Style::ink(MINT).bold();
    let cursor = if look.simple { "► " } else { "❯ " };
    let back = look.colors.rich().then_some(ROW_BACK);
    (Line::new(cursor, style), style, back)
}

fn table(
    look: &Look,
    state: &HubState,
    (shown, total): (&Shown, u64),
    devices: &[&Device],
    index: usize,
    width: usize,
    count: usize,
) -> Vec<Line> {
    let inner = width - 4;
    let title = look.heading(look.say(Word::Devices), false);
    if devices.is_empty() {
        let mut body = vec![plain(look.say(Word::WaitingForDevice))];
        if count > 1 {
            let address = format!("http://{}", state.address);
            body.push(look.muted(&Word::PointDevice.with(look.language, &address)));
        }
        return look.panel(title, "", width, body);
    }
    let tab = shown.tab;
    let tag = |device: &Device| {
        if state.local.as_deref() != Some(device.id.as_str()) {
            return String::new();
        }
        let word = if inner >= 70 {
            Word::ThisDevice
        } else {
            Word::Local
        };
        format!(" · {}", look.say(word).to_lowercase())
    };
    let longest = |heading: Option<Word>, text: &dyn Fn(&Device) -> String| {
        let rows = devices.iter().map(|device| cells(&text(device))).max();
        let heading = heading.map_or(0, |word| cells(look.say(word)));
        rows.unwrap_or(0).max(heading)
    };
    let time = |device: &Device| ago(look, device.time, shown.now);
    let names = longest(None, &|device| device.name.clone() + &tag(device)).min(30) + 2;
    let system = if inner >= 70 {
        longest(Some(Word::System), &|device| device.system.clone()).min(14) + 2
    } else {
        0
    };
    let tokens = 8.max(cells(look.say(Word::Tokens)) + 1);
    let cost = if inner >= 92 { 13 } else { 0 };
    let last = longest(Some(Word::LastSync), &time) + 2;
    let used = 4 + names + system + tokens + 7 + cost + last;
    let bar = Some(inner.saturating_sub(used).min(24)).filter(|&bar| bar >= 6);
    // Every row puts its figures into the same columns.
    let row = |start: Line, system_text: Line, amount: Line, share: Line, price: Line, at: Line| {
        let mut end = Line::default();
        if system > 0 {
            end = end.then(system_text.fill(system));
        }
        end = end.then(amount);
        if let Some(bar) = bar {
            end = end.then(share.fill(bar + 7));
        }
        end = end.then(price).then(at);
        start.beside(end, inner)
    };
    let head = |word, size| look.muted(&right(look.say(word), size));
    let mut body = vec![row(
        look.muted(&format!("    {}", look.say(Word::Device))),
        look.muted(look.say(Word::System)),
        head(Word::Tokens, tokens),
        look.muted(&format!("  {}", look.say(Word::Share))),
        head(Word::Cost, cost),
        head(Word::LastSync, last),
    )];
    let start = first(devices.len(), count, index);
    let end = (start + count).min(devices.len());
    for (at, device) in devices.iter().enumerate().take(end).skip(start) {
        let period = &device.periods[tab];
        let (cursor, style, back) = active(look, at == index);
        let (glyph, tone, _) = mark(look, device.status);
        let tag = tag(device);
        let taken = 4 + system + tokens + bar.map_or(0, |bar| bar + 7) + cost + last;
        let room = inner.saturating_sub(taken + cells(&tag) + 1);
        let name = cursor
            .and(&format!("{glyph} "), tone)
            .and(&middle(&device.name, room), style)
            .then(look.muted(&tag));
        let amount = if period.total > 0 {
            Line::new(&right(&look.compact(period.total), tokens), style)
        } else {
            look.muted(&right("—", tokens))
        };
        let share = match bar {
            Some(bar) if period.total > 0 => {
                let part = period.total as f64 / total.max(1) as f64;
                let color = period.tools.first().and_then(|tool| tool.color);
                let share = percent(period.total, total.max(period.total));
                Line::default()
                    .space(2)
                    .then(look.meter(part.min(1.0), bar, color))
                    .then(look.muted(&right(&share, 5)))
            }
            _ => Line::default(),
        };
        let price = if period.total > 0 && cost > 0 {
            look.cost(period.cost, period.unpriced)
        } else {
            String::new()
        };
        let line = row(
            name,
            look.muted(&cut(&device.system, system.saturating_sub(1))),
            amount,
            share,
            look.muted(&right(&price, cost)),
            look.muted(&right(&time(device), last)),
        );
        body.push(line.on(back));
    }
    let hint = if devices.len() > count {
        format!("{}–{end} / {}", start + 1, devices.len())
    } else {
        String::new()
    };
    look.panel(title, &hint, width, body)
}

fn detail(look: &Look, device: &Device, shown: &Shown, width: usize) -> Vec<Line> {
    let inner = width - 4;
    let period = &device.periods[shown.tab];
    let status = look.say(mark(look, device.status).2).to_lowercase();
    let hint = if width < 40 {
        status
    } else {
        format!("{status} · {}", ago(look, device.time, shown.now))
    };
    let mut about = vec![device.system.clone()];
    about.extend(device.detail.iter().cloned());
    let mut tools = Line::default();
    for (index, tool) in period.tools.iter().take(3).enumerate() {
        let next = Line::default()
            .space(if index > 0 { 2 } else { 0 })
            .then(look.swatch(tool.color))
            .and(&cut(&tool.label, 20), Style::PLAIN)
            .then(look.muted(&format!(" {}", percent(tool.tokens, period.total))));
        if index > 0 && tools.width() + next.width() > inner {
            break;
        }
        tools = tools.then(next);
    }
    if period.total == 0 {
        tools = look.muted(look.say(Word::NoUsage));
    }
    let cost = if period.total > 0 {
        look.muted(&format!("  {} ", look.say(Word::Cost)))
            .and(&look.cost(period.cost, period.unpriced), Style::PLAIN)
    } else {
        Line::default()
    };
    let model = period.models.first().map_or_else(Line::default, |model| {
        let name = look.muted(&format!("{} ", look.say(Word::TopModel)));
        let room = inner.saturating_sub(cost.width());
        if name.width() + 10 > room {
            plain(&middle(&model.label, room))
        } else {
            let room = room - name.width();
            name.and(&middle(&model.label, room), Style::PLAIN)
        }
    });
    let body = [
        look.muted(&about.join(" · ")),
        tools,
        model.beside(cost, inner),
    ];
    look.panel(look.heading(&device.name, false), &hint, width, body)
}

fn compact(
    look: &Look,
    period: &Period,
    shown: &Shown,
    devices: &[&Device],
    index: usize,
    width: usize,
    rows: usize,
) -> Vec<Line> {
    let tab = shown.tab;
    let spaced = rows >= 12;
    let mut lines = Vec::new();
    if spaced {
        lines.push(Line::default());
    }
    let name = look.say([Word::Today, Word::Month, Word::Total][tab]);
    let tokens = Word::CountTokens.with(look.language, &look.compact(period.total));
    let live = devices
        .iter()
        .filter(|device| device.status == Status::Live)
        .count();
    let end = ink("● ", MINT).then(look.muted(&format!("{live} / {}", devices.len())));
    let mut head = look.muted(&format!("{name}  ")).and(&tokens, Style::BOLD);
    if width >= 58 {
        let cost = look.cost(period.cost, period.unpriced);
        head = head.then(look.muted(&format!("  {cost}")));
    }
    lines.push(head.beside(end, width));
    if devices.is_empty() {
        lines.push(look.muted(&cut(look.say(Word::WaitingForDevice), width)));
    }
    let count = rows.saturating_sub(if spaced { 7 } else { 5 }).max(1);
    let start = first(devices.len(), count, index);
    let time = |device: &Device| ago(look, device.time, shown.now);
    let last = devices.iter().map(|device| cells(&time(device))).max();
    let last = last.unwrap_or(0) + 2;
    for (at, device) in devices.iter().enumerate().skip(start).take(count) {
        let (cursor, style, back) = active(look, at == index);
        let (glyph, tone, _) = mark(look, device.status);
        let end = plain(&right(&look.compact(device.periods[tab].total), 7))
            .then(look.muted(&right(&time(device), last)));
        let room = width.saturating_sub(end.width() + 5);
        let line = cursor
            .and(&format!("{glyph} "), tone)
            .and(&middle(&device.name, room), style);
        lines.push(line.beside(end, width).on(back));
    }
    if spaced {
        lines.push(Line::default());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::super::agent_view::tests::{state as agent_state, text};
    use super::super::draw::LOOK;
    use super::*;
    use crate::language::Language;
    use serde_json::{Value, json};

    const NOW: &str = "2026-12-24T12:05:00Z";

    fn now() -> DateTime<Utc> {
        NOW.parse().unwrap()
    }

    fn hub(devices: usize) -> HubState {
        let period = |tokens: u64| {
            json!({
                "totalTokens": tokens, "costUsd": tokens as f64 / 1e6, "unpricedTokens": 1,
                "clients": {"codex": tokens / 2, "claude": tokens - tokens / 2},
                "models": {"claude-sonnet-4-6": tokens},
            })
        };
        let names = [
            "研究室のワークステーション",
            "laptop",
            "생성된 컴퓨터",
            "server\x1b[2J\u{202e}",
        ];
        let rows: Vec<Value> = (0..devices)
            .map(|index| {
                let tokens = 5_000_000 / (index as u64 + 1);
                json!({
                    "deviceId": format!("id-{index}"), "hostname": names[index % 4],
                    "platform": (["win32-x64", "darwin-arm64", "linux"][index % 3]),
                    "osVersion": "15.6", "agentVersion": "0.1.0", "stale": index % 3 > 0,
                    "receivedAt": if index % 3 == 2 { "2026-12-20T12:00:00Z" } else { "2026-12-24T12:01:00Z" },
                    "periods": {"today": period(tokens), "month": period(tokens), "allTime": period(tokens)},
                })
            })
            .collect();
        let days: Vec<_> = (0..30_u64)
            .map(|day| {
                let date = chrono::Local::now().date_naive() - chrono::Days::new(day);
                json!({"date": date, "tokens": day * 1_000})
            })
            .collect();
        let stats = json!({
            "devices": rows,
            "periods": {"today": period(12_000_000), "month": period(12_000_000), "allTime": period(12_000_000)},
            "historyPreview": {"daily": days},
        });
        HubState {
            fleet: Fleet::read(&stats, now(), Language::English),
            events: agent_state().events,
            address: "192.168.100.100:17324".into(),
            local: Some("id-1".into()),
        }
    }

    fn shown(tab: usize, selection: Option<&str>) -> Shown<'_> {
        Shown {
            tab,
            selection,
            now: now(),
        }
    }

    #[test]
    fn every_size_and_language_fits_and_ends_with_the_way_out() {
        let agent = agent_state();
        for devices in [0, 1, 3, 12] {
            let mut state = hub(devices);
            if devices == 1 {
                state.fleet.periods = Default::default();
                state.fleet.trend = None;
            }
            for language in Language::CHOICES {
                for (framed, simple) in [(true, false), (false, true)] {
                    let look = Look {
                        language,
                        framed,
                        simple,
                        ..LOOK
                    };
                    for columns in [12, 38, 42, 59, 60, 62, 80, 104, 200] {
                        for rows in [3, 10, 11, 12, 15, 17, 18, 20, 24, 30, 45] {
                            for agent in [None, Some(&agent)] {
                                let size = (columns, rows);
                                let lines = draw(&look, &state, agent, &shown(0, None), size);
                                let case = format!("{devices} {language:?} {size:?}");
                                assert!(lines.len() < rows, "{case}: {}", lines.len());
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
    fn the_table_lists_the_devices_and_the_selected_one_in_detail() {
        let state = hub(3);
        let lines = draw(&LOOK, &state, None, &shown(0, Some("id-1")), (110, 40));
        let page = text(&lines);
        for part in [
            "● Listening on 192.168.100.100:17324",
            "12,000,000 tokens  ·  $12.00 + ?",
            "3 devices   ● 1 live   ◐ 1 idle   ○ 1 offline",
            "❯ ◐ laptop · this device",
            "Windows",
            "4d ago",
            "╭─ laptop ",
            "idle · 4m ago",
            "macOS · 15.6 · arm64 · v0.1.0",
            "Top model Claude Sonnet 4.6",
            "↑ ↓ device",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        // The columns line up although two of the names are wide.
        let ends = |part: &str| {
            let lines = lines.iter().map(Line::text);
            let line = lines
                .filter(|line| line.contains('●') || line.contains('◐') || line.contains('○'))
                .find(|line| line.contains(part) && line.contains("ago") && !line.contains('╭'));
            let line = line.unwrap_or_else(|| panic!("{part}\n{page}"));
            cells(line.split_once(part).unwrap().0) + cells(part)
        };
        assert_eq!(ends("5M "), ends("2.5M "));
        assert_eq!(ends("5M "), ends("1.7M "));
        assert_eq!(ends("4d ago"), ends("4m ago"));
        // The whole row is marked, and a selection that left falls back to the first.
        let row = lines.iter().find(|line| line.text().contains('❯')).unwrap();
        let marked = row.parts().iter().filter(|(_, style)| style.back.is_some());
        let marked: usize = marked.map(|(text, _)| cells(text)).sum();
        assert_eq!(marked, 104);
        assert_eq!(selected(&state.fleet, 0, Some("gone")).1, 0);
    }

    #[test]
    fn a_long_list_scrolls_with_the_selection_and_shows_no_commands() {
        let state = hub(12);
        for (selection, range) in [
            ("id-0", "1–5 / 12"),
            ("id-6", "5–9 / 12"),
            ("id-11", "8–12 / 12"),
        ] {
            let lines = draw(&LOOK, &state, None, &shown(2, Some(selection)), (90, 22));
            let page = text(&lines);
            assert!(page.contains('❯'), "{page}");
            assert!(page.contains(range), "{range}\n{page}");
            assert!(!page.contains(['\x1b', '\u{202e}']));
        }
        let lines = draw(&LOOK, &hub(0), None, &shown(0, None), (110, 24));
        let page = text(&lines);
        assert!(page.contains("Waiting for the first device…"));
        assert!(page.contains("Connect a device to http://192.168.100.100:17324"));
    }
}
