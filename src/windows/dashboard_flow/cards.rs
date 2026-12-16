use super::graph::{Details, Key, Node};
use super::{Data, Palette, detail_tokens};
use crate::desktop_locale::{self, Text};
use crate::session_activity::State;
use crate::usage::Tool;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Response, Stroke, Ui};

pub(super) const HUB_HEIGHT: f32 = 57.5;
pub(super) const ENDPOINT_HEIGHT: f32 = 51.0;
const CARD_PADDING: f32 = 11.0;
const META_HEIGHT: f32 = 11.0;

pub(super) fn draw(
    ui: &mut Ui,
    node: &Node,
    height: f32,
    limit: u128,
    workspace: Option<&str>,
    data: &Data<'_>,
) -> Response {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    let accent = node
        .accent
        .map_or(palette.secondary, |tool| palette.tool_color(tool));
    let count = node.usage.tokens.map_or_else(
        || "—".to_owned(),
        |amount| units.compact_count(amount, language),
    );
    let priced = node.usage.priced();
    let cost = priced.map_or_else(
        || "—".to_owned(),
        |amount| {
            let formatted = data.display.dashboard_cost(language, amount);
            if node.usage.unpriced > 0 {
                format!("≈{formatted}")
            } else {
                formatted
            }
        },
    );
    let active = node.active_count > 0 || (node.key == Key::Device && data.has_output_rate());
    let active_label = if node.active_count > 0 {
        language
            .text(Text::DashboardActiveCount)
            .replace("{count}", &language.count(node.active_count))
    } else {
        String::new()
    };
    let mut rate = String::new();
    let (left, right, marks) = match &node.details {
        Details::Device => {
            if let Some(reading) = data.rate.filter(|value| value.tokens_per_second > 0.0) {
                rate = format!(
                    "{} tok/s",
                    language.count(reading.tokens_per_second.round() as u128)
                );
            }
            let description = if rate.is_empty() {
                workspace.unwrap_or_default()
            } else {
                &rate
            };
            (description, active_label.as_str(), &[][..])
        }
        Details::Workspace(tools) => ("", cost.as_str(), tools.as_slice()),
        Details::Session { model, .. } => {
            let name = model.as_ref().map_or_else(
                || node.accent.map_or("", |tool| tool.name()),
                |model| {
                    data.attribution
                        .models
                        .iter()
                        .find_map(|row| match &row.key {
                            super::dashboard_attribution::Key::Model(id) if id == model => {
                                Some(row.label.as_str())
                            }
                            _ => None,
                        })
                        .unwrap_or(model)
                },
            );
            (name, cost.as_str(), &[][..])
        }
        Details::Attribution => ("", cost.as_str(), &[][..]),
    };
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), height));
    let interactive = node.key != Key::Unclassified;
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("flow-node", node.key.display_id())),
        if interactive {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let status = match node.details {
        Details::Session {
            state: State::Running,
            ..
        } => language.text(Text::DashboardWorkRunning),
        Details::Session {
            state: State::Waiting,
            ..
        } => language.text(Text::DashboardWorkWaiting),
        _ => "",
    };
    response.widget_info(|| {
        let mut label = format!("{} · {count} {}", node.label, language.text(Text::Tokens));
        for value in [status, left, right] {
            if !value.is_empty() && value != "—" {
                label.push_str(" · ");
                label.push_str(value);
            }
        }
        for tool in marks {
            label.push_str(" · ");
            label.push_str(tool.name());
        }
        if priced.is_none() && !matches!(node.details, Details::Device) {
            label.push_str(" · ");
            label.push_str(language.text(Text::CostUnavailable));
        } else if node.usage.unpriced > 0 {
            label.push_str(" · ");
            label.push_str(language.text(Text::DashboardActivityPartial));
        }
        let role = if interactive {
            egui::Role::Button
        } else {
            egui::Role::Label
        };
        egui::WidgetInfo::labeled(role, ui.is_enabled(), label)
    });
    let overlay = if ui.visuals().dark_mode {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let border = if response.has_focus() {
        palette.accent
    } else if active {
        palette.card.lerp_to_gamma(accent, 0.34)
    } else if response.hovered() {
        overlay.gamma_multiply(0.22)
    } else {
        overlay.gamma_multiply(0.12)
    };
    let fill = if response.hovered() {
        overlay.gamma_multiply(0.042)
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        10,
        fill,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink2(egui::vec2(CARD_PADDING, 8.0));
    let title_center = inner.top() + 7.0;
    let icon = egui::pos2(inner.left() + 5.0, title_center);
    let mut title_x = inner.left() + 15.0;
    match node.key {
        Key::Device => device_mark(ui, icon, palette.secondary),
        Key::Workspace(_) => workspace_mark(ui, icon, palette.secondary),
        _ => {
            if let Some(tool) = node.accent {
                super::super::home::tool_mark(ui, icon, tool, accent);
            } else {
                painter.circle_filled(icon, 2.4, accent);
            }
        }
    }
    if !status.is_empty() {
        let mark = egui::pos2(title_x + 2.0, title_center);
        if matches!(
            node.details,
            Details::Session {
                state: State::Waiting,
                ..
            }
        ) {
            painter.circle_stroke(mark, 2.5, Stroke::new(1.0, accent));
        } else {
            painter.circle_filled(mark, 2.5, accent);
        }
        title_x += 9.0;
    }
    text_pair(
        ui,
        row(title_x, inner.right(), title_center, 14.0),
        &node.label,
        &count,
        (11.5, palette.text),
        &[],
    );
    let meta_center = title_center + 17.0;
    text_pair(
        ui,
        row(inner.left(), inner.right(), meta_center, META_HEIGHT),
        left,
        right,
        (10.0, palette.secondary),
        marks,
    );
    if height == HUB_HEIGHT {
        let track = Rect::from_min_size(
            egui::pos2(inner.left(), inner.bottom() - 2.5),
            egui::vec2(inner.width(), 2.5),
        );
        painter.rect_filled(track, 2, palette.secondary.gamma_multiply(0.12));
        if let Some(tokens) = node.usage.tokens.filter(|&amount| amount > 0) {
            let portion = (tokens as f32 / limit.max(1) as f32).clamp(0.04, 1.0);
            painter.rect_filled(
                Rect::from_min_size(
                    track.min,
                    egui::vec2(track.width() * portion, track.height()),
                ),
                2,
                accent.gamma_multiply(if active { 0.80 } else { 0.53 }),
            );
        }
    }
    response
}

fn row(left: f32, right: f32, center: f32, height: f32) -> Rect {
    Rect::from_min_max(
        egui::pos2(left.min(right), center - height * 0.5),
        egui::pos2(right, center + height * 0.5),
    )
}

fn text_pair(ui: &Ui, row: Rect, left: &str, right: &str, style: (f32, Color32), marks: &[Tool]) {
    let painter = ui.painter_at(row);
    let font = FontId::proportional(style.0);
    let right_width = if right.is_empty() {
        0.0
    } else {
        let value = painter.layout_no_wrap(right.to_owned(), font.clone(), style.1);
        let width = value.size().x;
        painter.galley(
            egui::pos2(row.right() - width, row.center().y - value.size().y * 0.5),
            value,
            style.1,
        );
        width + 7.0
    };
    let palette = Palette::workspace(ui);
    let available = row.width() - right_width;
    let shown_marks = marks.len().min((available.max(0.0) / 12.0) as usize);
    for (index, &tool) in marks.iter().take(shown_marks).enumerate() {
        let center = egui::pos2(row.left() + 4.0 + index as f32 * 12.0, row.center().y);
        super::super::home::tool_mark(ui, center, tool, palette.tool_color(tool));
    }
    let mark_width = shown_marks as f32 * 12.0;
    let available = available - mark_width;
    if !left.is_empty() && available > 0.0 {
        let mut layout = egui::text::LayoutJob::simple_singleline(left.to_owned(), font, style.1);
        layout.wrap.max_width = available;
        layout.wrap.max_rows = 1;
        layout.wrap.break_anywhere = true;
        let galley = painter.layout_job(layout);
        painter.galley(
            egui::pos2(
                row.left() + mark_width,
                row.center().y - galley.size().y * 0.5,
            ),
            galley,
            style.1,
        );
    }
}

fn device_mark(ui: &Ui, center: Pos2, color: Color32) {
    let painter = ui.painter();
    let stroke = Stroke::new(0.9, color);
    painter.rect_stroke(
        Rect::from_center_size(center - egui::vec2(0.0, 1.0), egui::vec2(10.0, 7.0)),
        2,
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            center + egui::vec2(-3.0, 4.0),
            center + egui::vec2(3.0, 4.0),
        ],
        stroke,
    );
}

fn workspace_mark(ui: &Ui, center: Pos2, color: Color32) {
    let path = [
        (-5., 4.),
        (-5., -4.),
        (-1., -4.),
        (1., -2.),
        (5., -2.),
        (5., 4.),
        (-5., 4.),
    ]
    .map(|(x, y)| center + egui::vec2(x, y));
    ui.painter()
        .add(egui::Shape::line(path.to_vec(), Stroke::new(0.9, color)));
}
