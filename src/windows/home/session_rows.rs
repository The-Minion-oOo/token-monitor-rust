use super::{fading_line, jump_mark, section_open, text_column, tool_mark};
use crate::desktop_look::{bold, icons};
use crate::desktop_ui::compact_tokens;
use crate::session_activity::State;
use crate::transcripts::is_conversation_uuid;
use crate::usage::{ClaudeProcessSession, HomeSession, Tool};
use crate::windows::{
    appearance::Palette,
    model_settings::{Aliases, label as model_label},
    surface::client_animations_enabled,
};
use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText, Ui};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;
use std::time::Duration;

pub(in crate::windows) enum Open {
    List,
    Session(Tool, String),
    ClaudeProcess(String),
}

pub(in crate::windows) fn claude_process_title(id: &str, title: Option<&str>) -> String {
    if let Some(title) = title {
        return title.to_owned();
    }
    if is_conversation_uuid(id) {
        format!("Claude Code session · {}", &id[..8])
    } else {
        "Claude Code session".to_owned()
    }
}

enum PreviewRow<'a> {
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

fn preview_rows<'a>(
    rows: &'a [HomeSession],
    processes: &'a BTreeMap<String, ClaudeProcessSession>,
    now: DateTime<Utc>,
    limit: usize,
) -> impl Iterator<Item = (PreviewRow<'a>, State)> {
    let measured_claude: BTreeSet<_> = rows
        .iter()
        .filter(|row| row.key.0 == Tool::Claude)
        .map(|row| row.key.1.as_str())
        .collect();
    let mut entries: Vec<_> = rows
        .iter()
        .map(PreviewRow::Recorded)
        .chain(processes.iter().filter_map(|(id, process)| {
            (matches!(
                process.state(now.timestamp_millis()),
                Some(State::Running | State::Waiting)
            ) && !measured_claude.contains(id.as_str()))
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
) -> Option<Open> {
    let now = Utc::now();
    let now_ms = now.timestamp_millis();
    let palette = Palette::workspace(ui);
    let (active, recent): (Vec<_>, Vec<_>) =
        preview_rows(rows, processes, now, limit).partition(|(_, state)| *state != State::Idle);
    let running = active
        .iter()
        .filter(|(_, state)| *state == State::Running)
        .count();
    let heading = ui.horizontal(|ui| {
        ui.label(bold(ui, "SESSIONS").color(ui.visuals().strong_text_color()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            jump_mark(ui, icons::SESSIONS, palette.secondary);
            if running != 0 {
                ui.small(
                    RichText::new(format!("{running} running"))
                        .monospace()
                        .color(palette.secondary),
                );
            }
        });
    });
    let mut open = section_open(
        ui,
        heading.response.rect,
        "home-sessions-list",
        "Open Sessions",
    )
    .then_some(Open::List);
    if rows.is_empty() && active.is_empty() {
        ui.small(RichText::new("No recent sessions.").color(palette.secondary));
        return open;
    }
    if let Some(expiry) = rows
        .iter()
        .filter_map(|row| row.expires_after(now))
        .chain(
            processes
                .values()
                .filter_map(|process| process.expires_after(now_ms)),
        )
        .min()
    {
        ui.ctx().request_repaint_after(expiry);
    }
    if let Some(wait) = rows
        .iter()
        .filter_map(|row| next_age(row.last_active_ms?, now_ms))
        .min()
    {
        ui.ctx().request_repaint_after(wait);
    }
    for (row, state) in &active {
        let target = match row {
            PreviewRow::Recorded(row) => session_row(ui, row, now, aliases, palette),
            PreviewRow::BeforeUsage(id, process) => {
                unmeasured_row(ui, id, process, *state, palette)
            }
        };
        if target.is_some() {
            open = target;
        }
    }
    if !active.is_empty() && !recent.is_empty() {
        let size = egui::vec2(ui.available_width(), 11.0);
        let (gap, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        fading_line(ui, gap.x_range(), gap.center().y);
        ui.small(RichText::new("Recent").monospace().color(palette.secondary));
    }
    for (row, _) in recent {
        if let PreviewRow::Recorded(row) = row
            && let Some(target) = session_row(ui, row, now, aliases, palette)
        {
            open = Some(target);
        }
    }
    open
}

fn unmeasured_row(
    ui: &mut Ui,
    id: &str,
    process: &ClaudeProcessSession,
    state: State,
    palette: Palette,
) -> Option<Open> {
    let name = claude_process_title(id, process.source.title.as_deref());
    let status = if state == State::Waiting {
        "Waiting"
    } else {
        "Running"
    };
    let heading = ui.horizontal(|ui| {
        let (mark, _) = ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::hover());
        tool_mark(ui, mark.center(), Tool::Claude, palette.text);
        ui.add(egui::Label::new(RichText::new(&name).monospace()).truncate());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.small("—");
        });
    });
    ui.small(RichText::new(status).monospace().color(palette.secondary));
    section_open(
        ui,
        heading.response.rect,
        ("home-session", Tool::Claude.index(), id),
        &format!("{name} · {status} · Tokens unavailable"),
    )
    .then(|| Open::ClaudeProcess(id.to_owned()))
}

fn session_row(
    ui: &mut Ui,
    row: &HomeSession,
    now: DateTime<Utc>,
    aliases: &Aliases,
    palette: Palette,
) -> Option<Open> {
    let state = row.state(now);
    let (tool, id) = &row.key;
    let fallback = || {
        let stem = id.rsplit(['/', '\\']).next().unwrap_or(id);
        let short: String = stem.chars().take(28).collect();
        format!("{} · {short}", tool.name())
    };
    let title = row.title.as_deref().map_or_else(fallback, str::to_owned);
    let age = ago(row.last_active_ms, now);
    let color = if state == State::Idle {
        palette.secondary
    } else {
        palette.text
    };
    let font = egui::FontId::monospace(egui::TextStyle::Small.resolve(ui.style()).size + 1.0);
    let height = (font.size + 5.0).max(16.0);
    let active = state != State::Idle;
    let (bounds, _) = ui.allocate_exact_size(
        egui::vec2(
            ui.available_width(),
            if active { height * 2.0 } else { height },
        ),
        egui::Sense::hover(),
    );
    let top = egui::Rect::from_min_size(bounds.min, egui::vec2(bounds.width(), height));
    let marker_y = top.center().y;
    tool_mark(
        ui,
        egui::pos2(bounds.left() + 5.0, marker_y),
        *tool,
        palette.text,
    );
    let state_marker = egui::pos2(bounds.left() + 21.0, marker_y);
    let paint = ui.painter();
    match state {
        State::Running => running_ring(ui, state_marker, palette.text, client_animations_enabled()),
        State::Waiting => {
            for x in [-1.4, 1.4] {
                paint.line_segment(
                    [
                        state_marker + egui::vec2(x, -2.9),
                        state_marker + egui::vec2(x, 2.9),
                    ],
                    egui::Stroke::new(1.0, palette.warning),
                );
            }
        }
        State::Idle => {
            paint.circle_filled(state_marker, 2.1, palette.secondary.gamma_multiply(0.5));
        }
    }
    let right = bounds.right();
    let count_left = right - font.size * 4.7;
    let title_right = if active {
        count_left - 7.0
    } else {
        count_left - font.size * 3.8 - 7.0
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
        &compact_tokens(row.tokens),
        &font,
        color,
        egui::Align::Max,
    );
    if active {
        let model_count = (row.model_count > 1).then(|| format!("{} models", row.model_count));
        let model = row
            .model
            .as_deref()
            .map(|model| model_label(aliases, model))
            .or(model_count.as_deref())
            .unwrap_or_default();
        let details = match (model.is_empty(), age.is_empty()) {
            (false, false) => format!("{model} · {age}"),
            (false, true) => model.to_owned(),
            (true, _) => age,
        };
        let lower = top.translate(egui::vec2(0.0, height));
        text_column(
            ui,
            lower,
            bounds.left() + 17.0..right,
            &details,
            &font,
            palette.secondary,
            egui::Align::Min,
        );
    } else {
        text_column(
            ui,
            top,
            title_right..count_left - 7.0,
            &age,
            &font,
            palette.secondary,
            egui::Align::Max,
        );
    }
    section_open(ui, bounds, ("home-session", tool.index(), id), &title)
        .then(|| Open::Session(*tool, id.clone()))
}

/// An open ring that turns while the row is in view and the window has focus. Every step
/// draws the whole window again, so it takes ten a second and rests behind another window.
fn running_ring(ui: &Ui, center: egui::Pos2, color: egui::Color32, animated: bool) {
    const TURN: f64 = 1.4;
    const STEPS: f64 = 14.0;
    let shown = egui::Rect::from_center_size(center, egui::Vec2::splat(8.0));
    let front = ui.input(|input| input.focused && input.viewport().visible() != Some(false));
    let step = if front && animated && ui.is_rect_visible(shown) {
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(TURN / STEPS));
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

fn ago(value: Option<i64>, now: DateTime<Utc>) -> String {
    let Some(stamp) = value else {
        return String::new();
    };
    let delta = now.timestamp_millis().saturating_sub(stamp);
    if delta < 60_000 {
        return String::new();
    }
    let minutes = delta.saturating_add(30_000) / 60_000;
    let hours = (minutes + 30) / 60;
    if minutes < 60 {
        format!("{minutes}m")
    } else if hours < 24 {
        format!("{hours}h")
    } else {
        format!("{}d", (hours + 12) / 24)
    }
}

/// Time until `ago` can show the next minute.
fn next_age(stamp: i64, now_ms: i64) -> Option<Duration> {
    let delta = now_ms.saturating_sub(stamp);
    let wait = if delta < 60_000 {
        60_000_i64.saturating_sub(delta)
    } else {
        60_000 - delta.saturating_add(30_000) % 60_000
    };
    u64::try_from(wait).ok().map(Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_ring_only_turns_in_view_of_the_front_window() {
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
        assert!(wait(true, false, false, 50.0, true) <= Duration::from_millis(100));
        for (state, wait) in [
            ("unfocused", wait(false, false, false, 50.0, true)),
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
        for age in [0, 1, 59_999, 60_000, 89_999, 90_000, 149_999, 150_000] {
            let stamp = now_ms - age;
            let wait = next_age(stamp, now_ms).unwrap().as_millis() as i64;
            let label = |after| ago(Some(stamp), now + chrono::TimeDelta::milliseconds(after));
            assert_eq!(label(0), label(wait - 1));
            assert_ne!(label(0), label(wait));
        }
    }
    use crate::usage::{Session, Tokens};

    #[test]
    fn home_limit_keeps_newer_and_older_unmeasured_active_sessions() {
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let rows = [HomeSession::new(&Session {
            tool: Tool::Codex,
            id: "recorded".into(),
            last_active_ms: Some(now_ms - 1_000),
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
        })];
        let mut processes = BTreeMap::from([(
            "older".into(),
            ClaudeProcessSession::fixture(State::Waiting, now_ms - 2_000),
        )]);
        let selected: Vec<_> = preview_rows(&rows, &processes, now, 1).collect();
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
        let selected: Vec<_> = preview_rows(&rows, &processes, now, 1).collect();
        assert!(matches!(
            selected.as_slice(),
            [
                (PreviewRow::BeforeUsage("newer", _), State::Running),
                (PreviewRow::BeforeUsage("older", _), State::Waiting),
            ]
        ));
        let later = now + chrono::TimeDelta::seconds(31);
        let selected: Vec<_> = preview_rows(&rows, &processes, later, 1).collect();
        assert!(matches!(
            selected.as_slice(),
            [(PreviewRow::Recorded(_), State::Idle)]
        ));
    }
}
