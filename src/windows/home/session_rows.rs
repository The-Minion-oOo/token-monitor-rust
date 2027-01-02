use super::{fading_line, section_open, text_column, tool_mark, usage_lines};
use crate::desktop_locale::{Language, Text, fill, language, phrase, text};
use crate::desktop_look::icons;
use crate::device_kind::Kind;
use crate::session_activity::State;
use crate::transcripts::{is_conversation_uuid, process_tool, transcript_id};
use crate::usage::{ClaudeProcessSession, HomeSession, Tool, with_subagents};
use crate::windows::{
    appearance::Palette,
    dashboard_drawer::Mark,
    detail_tokens, device_icons,
    model_settings::{Aliases, label as model_label},
    sessions::{RowLive, activity_name, paint_status},
    surface::{client_animations_enabled, uncovered},
};
use chrono::{DateTime, Utc};
use eframe::egui::{self, Ui};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;
use std::time::Duration;

pub(in crate::windows) enum Open {
    List,
    Session(Tool, String),
    ClaudeProcess(String),
}

pub(in crate::windows) fn claude_process_title(
    language: Language,
    id: &str,
    title: Option<&str>,
) -> String {
    if let Some(title) = title {
        return title.to_owned();
    }
    let tool = process_tool(id);
    let name = language.phrase(match tool {
        Tool::Codex => "Codex session",
        _ => "Claude session",
    });
    let id = transcript_id(tool, id);
    if is_conversation_uuid(id) {
        format!("{name} · {}", &id[..8])
    } else {
        name.to_owned()
    }
}

pub(in crate::windows) enum PreviewRow<'a> {
    Recorded(&'a HomeSession),
    BeforeUsage(&'a str, &'a ClaudeProcessSession),
}

impl PreviewRow<'_> {
    fn sort_time(&self) -> Option<i64> {
        match self {
            Self::Recorded(row) => row.last_active_ms,
            Self::BeforeUsage(_, process) => Some(process.since_ms),
        }
    }

    fn state(&self, now: DateTime<Utc>) -> State {
        match self {
            Self::Recorded(row) => row.state(now),
            Self::BeforeUsage(_, process) => {
                process.state(now.timestamp_millis()).unwrap_or(State::Idle)
            }
        }
    }
}

pub(in crate::windows) fn preview_rows<'a>(
    rows: &'a [HomeSession],
    measured: &[HomeSession],
    processes: &'a BTreeMap<String, ClaudeProcessSession>,
    now: DateTime<Utc>,
    limit: usize,
) -> impl Iterator<Item = (PreviewRow<'a>, State)> {
    let measured: BTreeSet<_> = measured
        .iter()
        .map(|row| (row.key.0, transcript_id(row.key.0, &row.key.1)))
        .collect();
    let mut entries: Vec<_> = rows
        .iter()
        .map(PreviewRow::Recorded)
        .chain(processes.iter().filter_map(|(id, process)| {
            let tool = process_tool(id);
            (matches!(
                process.state(now.timestamp_millis()),
                Some(State::Running | State::Waiting)
            ) && !measured.contains(&(tool, transcript_id(tool, id))))
            .then_some(PreviewRow::BeforeUsage(id, process))
        }))
        .collect();
    entries.sort_by_key(|row| Reverse(row.sort_time()));
    entries
        .into_iter()
        .enumerate()
        .filter_map(move |(index, row)| {
            let state = row.state(now);
            (index < limit || state != State::Idle).then_some((row, state))
        })
}

pub(in crate::windows) fn show(
    ui: &mut Ui,
    rows: &[HomeSession],
    processes: &BTreeMap<String, ClaudeProcessSession>,
    aliases: &Aliases,
    limit: usize,
    // Every session keeps its details, in the order of their last activity.
    detailed: bool,
    // The name and the kind of another device.
    device: impl Fn(&str) -> Option<(String, Kind)>,
) -> Option<Open> {
    let now = Utc::now();
    let now_ms = now.timestamp_millis();
    let palette = Palette::workspace(ui);
    let grouped = with_subagents(rows, now);
    let (active, recent): (Vec<_>, Vec<_>) = preview_rows(&grouped, rows, processes, now, limit)
        .partition(|(_, state)| detailed || *state != State::Idle);
    let running = active
        .iter()
        .filter(|(_, state)| *state == State::Running)
        .count();
    let none = rows.is_empty() && active.is_empty();
    let note = if none {
        Some(phrase(ui, "No sessions in this period").to_owned())
    } else {
        (running != 0).then(|| fill(ui, "{count} running", &[("count", &running)]))
    };
    let title = text(ui, Text::Sessions);
    let heading = usage_lines::heading(ui, title, note.as_deref(), icons::SESSIONS);
    let mut open = section_open(
        ui,
        heading,
        "home-sessions-list",
        phrase(ui, "Open Sessions"),
    )
    .then_some(Open::List);
    if none {
        crate::windows::ghosts::home_sessions(ui);
        return open;
    }
    let processes = processes.values();
    let expiries = processes.filter_map(|process| process.expires_after(now_ms));
    let changes = rows
        .iter()
        .chain(grouped.iter())
        .filter_map(|row| next_change(row, now));
    if let Some(wait) = changes.chain(expiries).min() {
        ui.ctx().request_repaint_after(wait);
    }
    for (row, state) in &active {
        let target = match row {
            PreviewRow::Recorded(row) => {
                let device = row.device.as_deref().and_then(&device);
                session_row(ui, (row, device), now, aliases, palette, detailed)
            }
            PreviewRow::BeforeUsage(id, process) => {
                unmeasured_row(ui, id, process, *state, palette)
            }
        };
        if target.is_some() {
            open = target;
        }
    }
    if !active.is_empty() && !recent.is_empty() {
        let small = egui::TextStyle::Body.resolve(ui.style()).size * 9.0 / 11.0;
        let label = usage_lines::line_height(small);
        let size = egui::vec2(ui.available_width(), label + 17.0 - usage_lines::LINE_GAP);
        let (gap, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        fading_line(ui, gap.x_range(), gap.top() + 4.0);
        let line = egui::Rect::from_min_size(gap.min + egui::vec2(0.0, 13.0), size);
        text_column(
            ui,
            line.with_max_y(line.top() + label),
            line.left()..line.right(),
            phrase(ui, "Recent"),
            &egui::FontId::monospace(small),
            palette.secondary,
            egui::Align::Min,
        );
    }
    for (row, _) in recent {
        if let PreviewRow::Recorded(row) = row {
            let device = row.device.as_deref().and_then(&device);
            if let Some(target) = session_row(ui, (row, device), now, aliases, palette, false) {
                open = Some(target);
            }
        }
    }
    open
}

/// Room for a session and its details.
fn two_lines(ui: &mut Ui, font: f32, small: f32) -> (egui::Rect, [egui::Rect; 2]) {
    let [top, lower] = [font, small].map(usage_lines::line_height);
    let size = egui::vec2(ui.available_width(), top + 2.0 + lower);
    let (bounds, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let top = bounds.with_max_y(bounds.top() + top);
    (bounds, [top, bounds.with_min_y(bounds.bottom() - lower)])
}

fn unmeasured_row(
    ui: &mut Ui,
    id: &str,
    process: &ClaudeProcessSession,
    state: State,
    palette: Palette,
) -> Option<Open> {
    let name = claude_process_title(language(ui), id, process.source.title.as_deref());
    let status = phrase(ui, activity_name(state));
    let font = egui::FontId::monospace(egui::TextStyle::Body.resolve(ui.style()).size);
    let small = egui::FontId::monospace(font.size * 10.0 / 11.0);
    let (bounds, [top, lower]) = two_lines(ui, font.size, small.size);
    let mark = egui::pos2(bounds.left() + 5.0, top.center().y);
    tool_mark(ui, mark, process_tool(id), palette.text);
    let (left, right) = (bounds.left() + 17.0, bounds.right());
    let end = right - font.size * 2.0;
    let color = palette.text;
    text_column(ui, top, left..end, &name, &font, color, egui::Align::Min);
    text_column(ui, top, end..right, "—", &small, color, egui::Align::Max);
    let color = palette.secondary;
    text_column(
        ui,
        lower,
        left..right,
        status,
        &small,
        color,
        egui::Align::Min,
    );
    section_open(
        ui,
        bounds,
        ("home-session", process_tool(id).index(), id),
        &format!("{name} · {status} · {}", phrase(ui, "Tokens unavailable")),
    )
    .then(|| Open::ClaudeProcess(id.to_owned()))
}

/// An open ring while a session runs, two bars while it waits, a check in a ring
/// once its turn ends, and a dot after that.
pub(in crate::windows) fn state_mark(
    ui: &Ui,
    center: egui::Pos2,
    state: State,
    finished: bool,
    palette: Palette,
) {
    let paint = ui.painter();
    match state {
        State::Running => running_ring(ui, center, palette.text, client_animations_enabled()),
        State::Waiting => {
            for x in [-1.4, 1.4] {
                paint.vline(
                    center.x + x,
                    center.y - 2.9..=center.y + 2.9,
                    egui::Stroke::new(1.0, palette.warning),
                );
            }
        }
        State::Idle if finished => {
            let mark = egui::Rect::from_center_size(center, egui::Vec2::splat(11.0));
            icons::paint(paint, icons::LINKED, mark, palette.secondary);
        }
        State::Idle => {
            paint.circle_filled(center, 2.1, palette.secondary.gamma_multiply(0.5));
        }
    }
}

pub(in crate::windows) fn state_name(state: State, finished: bool) -> Option<&'static str> {
    match state {
        State::Idle => finished.then_some("Finished"),
        state => Some(activity_name(state)),
    }
}

/// The latest model with the number of others, and the reasoning effort.
pub(in crate::windows) fn model_line(
    language: Language,
    row: &HomeSession,
    aliases: &Aliases,
) -> String {
    let model = match (row.models(), &row.setup.model) {
        ([only], _) => model_label(aliases, only).to_owned(),
        (models, Some(latest)) if models.len() > 1 => {
            let latest = model_label(aliases, latest);
            format!("{latest} +{}", models.len() - 1)
        }
        (models, _) if models.len() > 1 => {
            language.fill("{count} models", &[("count", &models.len())])
        }
        _ => String::new(),
    };
    [Some(model), row.setup.effort.clone()]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The title of a session, or its project, or the start of its ID.
pub(in crate::windows) fn session_name(row: &HomeSession) -> String {
    let named = row.title.as_ref().or(row.project.as_ref());
    named.cloned().unwrap_or_else(|| {
        let id = &row.key.1;
        let stem = id.rsplit(['/', '\\']).next().unwrap_or(id);
        stem.chars().take(12).collect()
    })
}

fn session_row(
    ui: &mut Ui,
    (row, device): (&HomeSession, Option<(String, Kind)>),
    now: DateTime<Utc>,
    aliases: &Aliases,
    palette: Palette,
    detailed: bool,
) -> Option<Open> {
    let state = row.state(now);
    let (tool, id) = &row.key;
    let title = session_name(row);
    let age = ago(row.last_active_ms, now);
    // Details take a second line.
    let active = detailed || state != State::Idle;
    let color = if active {
        palette.text
    } else {
        palette.secondary
    };
    let font = egui::FontId::monospace(egui::TextStyle::Body.resolve(ui.style()).size);
    let small = egui::FontId::monospace(font.size * 10.0 / 11.0);
    let (bounds, [top, lower]) = if active {
        two_lines(ui, font.size, small.size)
    } else {
        let size = egui::vec2(ui.available_width(), usage_lines::line_height(font.size));
        let (line, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        (line, [line, line])
    };
    let marker_y = top.center().y;
    tool_mark(
        ui,
        egui::pos2(bounds.left() + 5.0, marker_y),
        *tool,
        palette.text,
    );
    let state_marker = egui::pos2(bounds.left() + 21.0, marker_y);
    let finished = row.finished(now);
    state_mark(ui, state_marker, state, finished, palette);
    if let Some(name) = state_name(state, finished) {
        let name = phrase(ui, name);
        ui.interact(
            egui::Rect::from_center_size(state_marker, egui::Vec2::splat(10.0)),
            ui.scope_id().with(("home-session-state", tool.index(), id)),
            egui::Sense::hover(),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, name));
    }
    let right = bounds.right();
    let count_left = right - font.size * 4.7;
    let count = detail_tokens::compact(ui.ctx()).count(row.tokens);
    let painter = ui.painter().clone();
    let wide = |text: &str, font: &egui::FontId| {
        let text = text.to_owned();
        let galley = painter.layout_no_wrap(text, font.clone(), color);
        galley.size().x
    };
    let device_mark = |ui: &mut Ui, left: f32, line: egui::Rect, room: f32| {
        let (name, kind) = device.as_ref()?;
        let center = egui::pos2(left + 4.5, line.center().y);
        Mark::Peer(device_icons::peer(
            ui.ctx(),
            row.device.as_deref().unwrap_or_default(),
            *kind,
        ))
        .paint(ui, center, small.size, false);
        let start = left + 13.0;
        let end = start + wide(name, &small).min(room - 13.0).max(0.0);
        let color = palette.secondary;
        text_column(ui, line, start..end, name, &small, color, egui::Align::Min);
        Some(end)
    };
    // The title goes on up to the number, or to the device and the age before it.
    let age_left = count_left - 7.0 - wide(&age, &small);
    let title_right = if active {
        right - wide(&count, &font) - 6.0
    } else if let Some((name, _)) = &device {
        // Both have to be read, so the title gives up at most a third of its room.
        let own = (wide(name, &small) + 13.0).min((age_left - bounds.left() - 32.0) / 3.0);
        let left = age_left - 6.0 - own;
        device_mark(ui, left, top, own);
        left - 6.0
    } else {
        age_left - 6.0
    };
    text_column(
        ui,
        top,
        bounds.left() + 32.0..title_right,
        &title,
        &font,
        color,
        egui::Align::Min,
    );
    text_column(
        ui,
        top,
        count_left..right,
        &count,
        &font,
        color,
        egui::Align::Max,
    );
    if active {
        let model = model_line(language(ui), row, aliases);
        // Without details its mark already says that it just did something.
        let age = Some(age).filter(|age| detailed || age != UNDER_A_MINUTE);
        let age = age.unwrap_or_default();
        let details = match (model.is_empty(), age.is_empty()) {
            (false, false) => format!("{model} · {age}"),
            (false, true) => model,
            (true, _) => age,
        };
        let status_top = egui::pos2(right, lower.center().y - small.size * 0.6);
        let status = paint_status(ui, status_top, &small, RowLive::of(row, now), palette);
        let end = status.map_or(right, |status| status.left() - 6.0);
        let left = bounds.left() + 17.0;
        let named = device_mark(ui, left, lower, (end - left) / 2.0);
        let details = match named {
            Some(_) if !details.is_empty() => format!(" · {details}"),
            _ => details,
        };
        text_column(
            ui,
            lower,
            named.unwrap_or(left)..end,
            &details,
            &small,
            palette.secondary,
            egui::Align::Min,
        );
    } else {
        text_column(
            ui,
            top,
            age_left - 6.0..count_left - 7.0,
            &age,
            &small,
            palette.secondary,
            egui::Align::Max,
        );
    }
    let key = ("home-session", tool.index(), id, row.device.as_deref());
    let label = match &device {
        Some((name, _)) => format!("{title} · {name}"),
        None => title,
    };
    section_open(ui, bounds, key, &label).then(|| match row.device {
        // Only the device that ran it has the log.
        Some(_) => Open::List,
        None => Open::Session(*tool, id.clone()),
    })
}

/// An open ring that turns while it can be seen, also beside the window in use. Each step draws
/// the whole window again, but with fewer of them it would blink instead of turn.
fn running_ring(ui: &Ui, center: egui::Pos2, color: egui::Color32, animated: bool) {
    const TURN: f64 = 1.4;
    const STEPS: f64 = 28.0;
    let shown = egui::Rect::from_center_size(center, egui::Vec2::splat(8.0));
    let seen = animated
        && ui.is_rect_visible(shown)
        && ui.input(|input| input.viewport().visible() != Some(false));
    let step = if seen {
        // Under another window it looks now and then whether that is gone.
        let wait = if uncovered(ui, center) {
            TURN / STEPS
        } else {
            1.0
        };
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(wait));
        (ui.input(|input| input.time) / TURN * STEPS).floor() % STEPS
    } else {
        0.0
    };
    let start = (step / STEPS) as f32 * TAU;
    let points = (0..=20)
        .map(|index| {
            let angle = start + TAU * 0.8 * index as f32 / 20.0;
            center + egui::Vec2::angled(angle) * 3.4
        })
        .collect();
    let line = egui::Stroke::new(1.0, color);
    ui.painter().add(egui::Shape::line(points, line));
}

pub(in crate::windows) const UNDER_A_MINUTE: &str = "<1m";

pub(in crate::windows) fn ago(value: Option<i64>, now: DateTime<Utc>) -> String {
    let Some(stamp) = value else {
        return String::new();
    };
    let delta = now.timestamp_millis().saturating_sub(stamp);
    let minutes = delta.saturating_add(30_000) / 60_000;
    let hours = (minutes + 30) / 60;
    if minutes < 1 {
        UNDER_A_MINUTE.into()
    } else if minutes < 60 {
        format!("{minutes}m")
    } else if hours < 24 {
        format!("{hours}h")
    } else {
        format!("{}d", (hours + 12) / 24)
    }
}

/// When the state, the age or another reading of a row changes by itself.
fn next_change(row: &HomeSession, now: DateTime<Utc>) -> Option<Duration> {
    // A quiet row shows no cache minutes.
    let reading = if row.state(now) != State::Idle || row.finished(now) {
        row.changes_after(now)
    } else {
        row.expires_after(now)
    };
    let age = row
        .last_active_ms
        .and_then(|stamp| next_age(stamp, now.timestamp_millis()));
    reading.into_iter().chain(age).min()
}

/// Time until `ago` shows something else.
fn next_age(stamp: i64, now_ms: i64) -> Option<Duration> {
    let delta = now_ms.saturating_sub(stamp);
    let minutes = delta.saturating_add(30_000) / 60_000;
    let hours = (minutes + 30) / 60;
    let next = if minutes < 60 {
        minutes.max(0) + 1
    } else if hours < 24 {
        hours * 60 + 30
    } else {
        ((hours + 12) / 24 * 24 + 12) * 60 - 30
    };
    let wait = (next.saturating_mul(60_000) - 30_000).saturating_sub(delta);
    u64::try_from(wait).ok().map(Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_ring_turns_wherever_it_can_be_seen() {
        let wait = |focused, covered, minimized, y, animated| {
            let ctx = egui::Context::default();
            let mut wait = Duration::MAX;
            // The first frames settle the fonts and layout.
            for _ in 0..20 {
                let mut input = egui::RawInput {
                    focused,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 100.0),
                    )),
                    ..Default::default()
                };
                let root = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
                root.minimized = Some(minimized);
                root.occluded = Some(covered);
                let mut output = ctx.run_ui(input, |ui| {
                    let scroll = egui::ScrollArea::vertical().vertical_scroll_offset(0.0);
                    scroll.show(ui, |ui| {
                        ui.set_height(900.0);
                        running_ring(ui, egui::pos2(50.0, y), egui::Color32::BLACK, animated);
                    });
                });
                output.textures_delta.clear();
                wait = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            }
            wait
        };
        let step = Duration::from_millis(51);
        assert!(wait(true, false, false, 50.0, true) <= step);
        assert!(wait(false, false, false, 50.0, true) <= step);
        for (state, wait) in [
            ("covered", wait(true, true, false, 50.0, true)),
            ("minimised", wait(true, false, true, 50.0, true)),
            ("scrolled out", wait(true, false, false, 500.0, true)),
            ("reduced motion", wait(true, false, false, 50.0, false)),
        ] {
            assert_eq!(wait, Duration::MAX, "{state}");
        }
    }

    #[test]
    fn session_ages_redraw_exactly_when_the_label_changes() {
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        const MINUTE: i64 = 60_000;
        let hours = [59, 60, 89, 90, 200, 1409, 1410, 2129, 2130, 9000].map(|age| age * MINUTE);
        let minutes = [
            0, 1, 29_999, 30_000, 60_000, 89_999, 90_000, 149_999, 150_000,
        ];
        for age in minutes.into_iter().chain(hours) {
            let stamp = now_ms - age;
            let wait = next_age(stamp, now_ms).unwrap().as_millis() as i64;
            let label = |after| ago(Some(stamp), now + chrono::TimeDelta::milliseconds(after));
            assert_eq!(label(0), label(wait - 1));
            assert_ne!(label(0), label(wait));
        }
        let label = |age| ago(Some(now_ms - age), now);
        let shown = [-5_000, 29_999, 30_000, 89_999, 90_000].map(label);
        assert_eq!(shown, ["<1m", "<1m", "1m", "1m", "2m"]);
    }
    use crate::session_activity::{Context, Live, Setup};
    use crate::usage::{Session, Tokens};
    use crate::windows::session_settings;

    #[test]
    fn rows_mark_each_state_and_show_context_or_cache_while_live() {
        let now = Utc::now();
        let row = |id: &str, title: &str, state, finished, tokens: Option<u64>| {
            let count = |input| Tokens {
                input,
                ..Tokens::default()
            };
            let session = Session {
                tool: Tool::Claude,
                id: id.into(),
                last_active_ms: Some(now.timestamp_millis()),
                tokens: count(70),
                models: [
                    ("model-a".to_owned(), count(40)),
                    ("model-b".to_owned(), count(30)),
                ]
                .into(),
                projects: Default::default(),
                local_cost: Default::default(),
                native_total: None,
                recorded_calls: None,
                metadata: crate::usage::SessionMetadata {
                    title: Some(title.into()),
                    ..Default::default()
                },
            };
            let setup = Setup {
                model: Some("model-b".into()),
                effort: Some("high".into()),
            };
            let live = Live {
                state,
                finished,
                context: tokens.map(|tokens| Context {
                    tokens,
                    window: 200_000,
                }),
                cache: Some(crate::session_activity::PromptCache {
                    used_ms: now.timestamp_millis() - 10_000,
                    seconds: 300,
                }),
                ..Live::default()
            };
            HomeSession::fixture(&session, setup, live)
        };
        let rows = [
            row("a", "Sort shelves", State::Running, false, Some(150_000)),
            row("b", "Paint gate", State::Waiting, false, None),
            row("c", "Count crates", State::Idle, true, Some(20_000)),
        ];
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let draw_rows = |rows: &[HomeSession], detailed| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(320.0);
                show(
                    ui,
                    rows,
                    &BTreeMap::new(),
                    &Aliases::default(),
                    5,
                    detailed,
                    |id| (id == "laptop").then(|| ("My laptop".to_owned(), Kind::Laptop)),
                );
            });
            output.textures_delta.clear();
            output
        };
        let draw = |detailed| draw_rows(&rows, detailed);
        let output = draw(false);
        let tree = output.platform_output.accesskit_update.unwrap();
        let mut marks: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Image)
            .filter_map(|(_, node)| node.label())
            .collect();
        marks.sort_unstable();
        assert_eq!(marks, ["Finished", "Running", "Waiting for you"]);
        let texts = |shapes: Vec<egui::epaint::ClippedShape>| -> Vec<_> {
            let texts = shapes.iter().filter_map(|draw| match &draw.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            });
            texts.collect()
        };
        let has = |texts: &[String], text: &str| texts.iter().any(|shown| shown == text);
        let just_now = |texts: &[String]| texts.iter().filter(|text| text.contains("<1m")).count();
        let shown = texts(output.shapes);
        for text in ["model-b +1 · high", "75%", "Cache 5m", "Recent"] {
            assert!(has(&shown, text), "{text}: {shown:?}");
        }
        // Only a row at rest says that it is under a minute old.
        assert_eq!(just_now(&shown), 1, "{shown:?}");
        // The finished row keeps its single line.
        assert!(!has(&shown, "10%"), "{shown:?}");

        // With details, every row has them and keeps its place, however new it is.
        let detailed = texts(draw(true).shapes);
        assert!(
            has(&detailed, "10%") && !has(&detailed, "Recent"),
            "{detailed:?}"
        );
        assert_eq!(just_now(&detailed), 3, "{detailed:?}");

        // One that ran elsewhere names its device, at rest and at work.
        let mut remote = rows.clone();
        for row in &mut remote {
            row.device = Some("laptop".into());
        }
        let shown = texts(draw_rows(&remote, false).shapes);
        let named = shown.iter().filter(|text| *text == "My laptop").count();
        assert_eq!(named, 3, "{shown:?}");
        assert!(has(&shown, " · model-b +1 · high"), "{shown:?}");

        // The gauge can count what is left instead.
        session_settings::set(&ctx, true, true);
        let left = texts(draw(true).shapes);
        assert!(has(&left, "25%") && has(&left, "90%"), "{left:?}");
        assert!(!has(&left, "75%"), "{left:?}");
    }

    fn codex(id: &str, last_active_ms: i64) -> Session {
        Session {
            tool: Tool::Codex,
            id: id.into(),
            last_active_ms: Some(last_active_ms),
            tokens: Tokens {
                input: 70,
                ..Tokens::default()
            },
            models: BTreeMap::new(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        }
    }

    #[test]
    fn a_session_before_its_usage_is_named_after_its_tool() {
        let id = "990e64b1-34cd-4188-9d9c-c0938e23ef10";
        let log = format!("rollout-2026-12-14T09-10-11-{id}");
        let name = |id: &str| claude_process_title(Language::English, id, None);
        assert_eq!(name(id), "Claude session · 990e64b1");
        assert_eq!(name(&log), "Codex session · 990e64b1");
    }

    #[test]
    fn a_session_without_a_title_shows_its_project_and_then_its_id() {
        let id = "2026/12/rollout-2026-12-14T09-10-11-generated";
        let mut row = HomeSession::new(&codex(id, 1));
        assert_eq!(session_name(&row), "rollout-2026");
        row.project = Some("harbor-web".into());
        assert_eq!(session_name(&row), "harbor-web");
        row.title = Some("Paint gate".into());
        assert_eq!(session_name(&row), "Paint gate");
    }

    #[test]
    fn home_limit_keeps_newer_and_older_unmeasured_active_sessions() {
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let rows = [HomeSession::new(&codex("recorded", now_ms - 1_000))];
        let mut processes = BTreeMap::from([(
            "older".into(),
            ClaudeProcessSession::fixture(State::Waiting, now_ms - 2_000),
        )]);
        let selected: Vec<_> = preview_rows(&rows, &rows, &processes, now, 1).collect();
        assert!(matches!(
            selected.as_slice(),
            [
                (PreviewRow::Recorded(_), State::Idle),
                (PreviewRow::BeforeUsage("older", _), State::Waiting),
            ]
        ));
        processes.insert(
            "newer".into(),
            ClaudeProcessSession::fixture(State::Running, now_ms),
        );
        let selected: Vec<_> = preview_rows(&rows, &rows, &processes, now, 1).collect();
        assert!(matches!(
            selected.as_slice(),
            [
                (PreviewRow::BeforeUsage("newer", _), State::Running),
                (PreviewRow::BeforeUsage("older", _), State::Waiting),
            ]
        ));
        let later = now + chrono::TimeDelta::seconds(31);
        let selected: Vec<_> = preview_rows(&rows, &rows, &processes, later, 1).collect();
        assert!(matches!(
            selected.as_slice(),
            [(PreviewRow::Recorded(_), State::Idle)]
        ));
    }

    #[test]
    fn a_restored_group_keeps_its_parent_and_only_one_row_for_its_measured_child() {
        let now = Utc::now();
        let stamp = now.timestamp_millis();
        let mut child = codex("child", stamp);
        child.tool = Tool::Claude;
        child.metadata.parent = Some("parent".into());
        let mut parent = codex("parent", stamp - 1000);
        parent.tool = Tool::Claude;
        let total = child.total() + parent.total();
        let snapshot = crate::usage::Snapshot {
            day: now.date_naive(),
            total,
            tools: BTreeMap::new(),
            sessions: vec![child, parent],
        };
        let rows = crate::usage::saved_home_sessions(&snapshot, 1, false);
        let grouped = with_subagents(&rows, now);
        let processes = BTreeMap::from([(
            "child".into(),
            ClaudeProcessSession::fixture(State::Running, stamp),
        )]);
        let shown: Vec<_> = preview_rows(&grouped, &rows, &processes, now, 1).collect();
        let [(PreviewRow::Recorded(row), _)] = shown.as_slice() else {
            panic!("expected only the parent")
        };
        assert_eq!(
            (row.key.1.as_str(), row.tokens),
            ("parent", u128::from(total))
        );
    }
}
