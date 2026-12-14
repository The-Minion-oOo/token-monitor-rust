use super::{jump_mark, section_open, text_column, tool_mark};
use crate::desktop_ui::compact_tokens;
use crate::session_activity::State;
use crate::usage::{HomeSession, Tool};
use crate::windows::{
    appearance::Palette,
    model_settings::{Aliases, label as model_label},
};
use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText, Ui};

pub(in crate::windows) enum Open {
    List,
    Session(Tool, String),
}

pub(in crate::windows) fn show(
    ui: &mut Ui,
    rows: &[HomeSession],
    aliases: &Aliases,
) -> Option<Open> {
    let now = Utc::now();
    let palette = Palette::workspace(ui);
    let running = rows
        .iter()
        .filter(|row| row.state(now) == State::Running)
        .count();
    let heading = ui.horizontal(|ui| {
        ui.small(RichText::new("SESSIONS").strong().monospace());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            jump_mark(ui, palette.secondary);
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
    if rows.is_empty() {
        ui.small(RichText::new("No recent sessions.").color(palette.secondary));
        return open;
    }
    if let Some(expiry) = rows.iter().filter_map(|row| row.expires_after(now)).min() {
        ui.ctx().request_repaint_after(expiry);
    }
    let active = rows.iter().filter(|row| row.state(now) != State::Idle);
    let mut recent = rows
        .iter()
        .filter(|row| row.state(now) == State::Idle)
        .take(5)
        .peekable();
    for row in active {
        if let Some(target) = session_row(ui, row, now, aliases, palette) {
            open = Some(target);
        }
    }
    if rows.iter().any(|row| row.state(now) != State::Idle) && recent.peek().is_some() {
        ui.separator();
        ui.small(RichText::new("Recent").monospace().color(palette.secondary));
    }
    for row in recent {
        if let Some(target) = session_row(ui, row, now, aliases, palette) {
            open = Some(target);
        }
    }
    open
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
        State::Running => {
            paint.circle_stroke(state_marker, 3.1, egui::Stroke::new(0.9, palette.text));
        }
        State::Waiting => {
            for x in [-1.4, 1.4] {
                paint.line_segment(
                    [
                        state_marker + egui::vec2(x, -2.9),
                        state_marker + egui::vec2(x, 2.9),
                    ],
                    egui::Stroke::new(1.0, palette.claude),
                );
            }
        }
        State::Idle => {
            paint.circle_filled(state_marker, 2.1, palette.secondary.gamma_multiply(0.5));
        }
    }
    let right = bounds.right() - 8.0;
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
