use super::super::dashboard_drawer::{self as drawer, Mark};
use super::super::scroll_fade::Fade;
use super::super::token_rate::{amount, reading};
use super::super::{Palette, dashboard_work, motion, rate_chart};
use super::status_label;
use crate::desktop_locale::{self, Text, phrase};
use crate::desktop_look::{self, Look, bold_font, capitals, icons, paint, scaled};
use crate::live_rate::{HISTORY, ModelRate, Rate, RateUnit, Velocity};
use eframe::egui::{self, Pos2, Rect, RichText, Ui, epaint, vec2};
use std::time::Instant;

const MODEL_ROW: f32 = 14.0;

/// Draws the card's contents and returns whether its unit was switched. `live` turns false
/// when the reading expires, which can be before the next frame arrives.
pub(super) fn card(
    ui: &mut Ui,
    velocity: &Velocity,
    live: bool,
    unit: RateUnit,
    running: usize,
    unavailable: bool,
) -> bool {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let current = velocity.current.filter(|_| live);
    let usage = current
        .map(|(usage, _)| usage)
        .or(velocity.sampled.then(Rate::default));
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.spacing_mut().interact_size.y = 15.0;
    ui.horizontal(|ui| {
        let title = language.text(Text::DashboardLiveVelocity);
        ui.label(capitals(ui, title, 11.0, 0.04).color(palette.secondary));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let status = if running > 0 {
                dashboard_work::active_text(language, running)
            } else {
                let status = if unavailable {
                    Text::UsageUnavailable
                } else if live {
                    Text::DashboardVelocityLive
                } else if velocity.sampled {
                    Text::DashboardVelocityIdle
                } else {
                    Text::DashboardVelocityWaiting
                };
                language.text(status).to_owned()
            };
            if running > 0 || live {
                let color = palette.text.gamma_multiply(0.88);
                status_label(ui, &status, color, palette.success());
            } else {
                let dot = palette.secondary.gamma_multiply(0.5);
                status_label(ui, &status, palette.secondary, dot);
            }
        });
    });
    ui.add_space(11.0);
    let mut switched = false;
    let width = ui.available_width();
    let chart = (width * 0.46).max(110.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.vertical(|ui| {
            ui.set_width((width - 14.0 - chart).max(0.0));
            ui.scope(|ui| {
                if !live {
                    ui.multiply_opacity(0.68);
                }
                switched = figure(ui, usage, unit);
            });
            ui.add_space(3.0);
            let second = usage.map_or_else(
                || "—".into(),
                |rate| {
                    let unit = unit.other();
                    format!("≈ {} {}", amount(ui, rate.value(unit)), unit.label())
                },
            );
            ui.label(
                RichText::new(second)
                    .size(scaled(ui, 11.0))
                    .color(palette.secondary),
            );
        });
        let (rect, _) = ui.allocate_exact_size(egui::vec2(chart, 54.0), egui::Sense::hover());
        sparkline(ui, rect, velocity, live, unit);
    });
    ui.add_space(5.0);
    models(ui, if live { &velocity.models } else { &[] }, unit);
    switched
}

/// The large rate, a button that switches its unit.
fn figure(ui: &mut Ui, usage: Option<Rate>, unit: RateUnit) -> bool {
    let palette = Palette::workspace(ui);
    let value = usage.map_or_else(|| "—".into(), |rate| amount(ui, rate.value(unit)));
    let mut text = egui::text::LayoutJob::default();
    let large = bold_font(ui, 30.0);
    let small = bold_font(ui, 12.5);
    // With these line heights both parts stand on one line.
    for (part, space, font, height, color) in [
        (value.as_str(), 0.0, large, 30.0, palette.text),
        (
            &format!(" {}", unit.label()),
            2.5,
            small,
            15.5,
            palette.secondary,
        ),
    ] {
        let mut format = egui::TextFormat::simple(font, color);
        format.line_height = Some(scaled(ui, height));
        text.append(part, space, format);
    }
    let figure = ui.add(egui::Button::new(text).frame(false));
    if figure.hovered() || figure.has_focus() {
        let shade = Look::of(ui).overlay(0.07);
        ui.painter()
            .rect_filled(figure.rect.expand2(egui::vec2(6.0, 0.0)), 8, shade);
        let mark = figure.rect.right_center() + vec2(9.5, 0.0);
        let mark = Rect::from_center_size(mark, vec2(9.0, 9.0));
        paint(ui.painter(), icons::SWAP, mark, palette.secondary);
    }
    figure
        .on_hover_text(phrase(ui, "Switch tok/s and TPM"))
        .clicked()
}

fn sparkline(ui: &Ui, rect: Rect, velocity: &Velocity, live: bool, unit: RateUnit) {
    let palette = Palette::workspace(ui);
    let painter = ui.painter();
    let place = |x: f32, y: f32| {
        egui::pos2(
            rect.left() + (x + 3.0) / 150.0 * rect.width(),
            rect.top() + y / 64.0 * rect.height(),
        )
    };
    let base = place(0.0, rate_chart::BASE).y;
    painter.hline(
        place(0.0, 0.0).x..=place(rate_chart::WIDTH, 0.0).x,
        base,
        (1.0, Look::of(ui).line(0.14)),
    );
    let now = Instant::now();
    let readings: Vec<_> = velocity
        .history
        .iter()
        .filter(|(at, _)| now.saturating_duration_since(*at) <= HISTORY)
        .map(|(at, rate)| (*at, rate.value(unit)))
        .collect();
    let id = ui.scope_id().with("rates");
    let animated = motion::visible(ui);
    let drawn = rate_chart::show(ui, id, &readings, unit, live, animated);
    let points: Vec<Pos2> = drawn
        .curve
        .into_iter()
        .map(|point| place(point.x, point.y))
        .collect();
    let Some(&last) = points.last() else { return };
    let color = palette
        .accent
        .lerp_to_gamma(palette.text, 0.72)
        .gamma_multiply(if live { 1.0 } else { 0.68 });
    if points.len() > 1 {
        // The shade is strongest at the highest point of the curve.
        let top = points.iter().map(|point| point.y).fold(base, f32::min);
        let mut area = epaint::Mesh::default();
        for point in &points {
            let height = (base - point.y) / (base - top).max(1.0);
            area.colored_vertex(*point, color.gamma_multiply(0.2 * height));
            area.colored_vertex(egui::pos2(point.x, base), egui::Color32::TRANSPARENT);
        }
        for index in 0..points.len() as u32 - 1 {
            let first = index * 2;
            area.add_triangle(first, first + 1, first + 2);
            area.add_triangle(first + 1, first + 2, first + 3);
        }
        painter.add(area);
        painter.line(points, (1.75, color));
    }
    if live {
        painter.circle_filled(last, 5.0, color.gamma_multiply(0.25));
    }
    let (size, strength) = drawn.dot;
    painter.circle_filled(last, 2.3 * size, color.gamma_multiply(strength));
}

/// Three rows tall whatever the count, so the card keeps its height.
fn models(ui: &mut Ui, models: &[ModelRate], unit: RateUnit) {
    let palette = Palette::workspace(ui);
    let mut rows: Vec<_> = models
        .iter()
        .map(|row| (row, unit.of(row.usage)))
        .filter(|(_, value)| *value > 0.0)
        .collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.label.cmp(&b.0.label)));
    ui.spacing_mut().item_spacing.y = 5.0;
    let row_height = scaled(ui, MODEL_ROW);
    let height = 3.0 * row_height + 10.0;
    let fade = Fade::begin(ui);
    let list = egui::ScrollArea::vertical()
        .id_salt("velocity-models")
        .auto_shrink([false, false])
        .max_height(height)
        .min_scrolled_height(height)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show_rows(ui, row_height, rows.len(), |ui, range| {
            for &(row, _) in &rows[range] {
                let size = egui::vec2(ui.available_width(), row_height);
                let (place, response) = ui.allocate_exact_size(size, egui::Sense::hover());
                let rate = reading(ui, row.usage, unit);
                let name = format!("{} · {rate}", row.label);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
                let mark = Mark::model(&row.model, palette.model_color(&row.model));
                let left = place.left_center();
                mark.paint(ui, left + egui::vec2(5.0, 0.0), 10.0, false);
                let font = desktop_look::font(ui, 11.0);
                let value = drawer::text(
                    ui,
                    place.right_center(),
                    egui::Align2::RIGHT_CENTER,
                    &rate,
                    font.clone(),
                    palette.secondary,
                    place.width(),
                );
                drawer::text(
                    ui,
                    left + egui::vec2(19.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    &row.label,
                    font,
                    palette.text.gamma_multiply(0.9),
                    value.left() - left.x - 26.0,
                );
            }
        });
    fade.ends(ui, &list);
}
