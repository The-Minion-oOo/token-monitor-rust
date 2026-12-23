use super::super::{Aliases, model_label};
use super::{Controls, ExtendedRange, Graph, Period, TrendBreakdown};
use crate::usage::Tool;
use eframe::egui::{self, Align, Button, FontId, Layout, Rect, RichText, Stroke, Ui, vec2};
use std::collections::BTreeSet;

const PAD: f32 = 10.0;
const GAP: f32 = 8.0;
const FILTER_WIDTH: f32 = 96.0;
const HEIGHT: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Geometry {
    pub groups: [Rect; 5],
}

pub(super) fn show(
    controls: &mut Controls,
    ui: &mut Ui,
    period: &mut Period,
    breakdown: &mut TrendBreakdown,
    aliases: &Aliases,
    options: &[(String, String)],
) -> Geometry {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let graph = ["Bars", "K-line"];
    let metric = ["Tokens", "Cost"];
    let axis = ["By tool", "By model"];
    let width = |labels: &[&str]| strip_width(ui, labels, &font);
    let full_dates = ["7 days", "30 days", "90 days", "1 year", "All"];
    let dates = if width(&full_dates) <= ui.available_width() {
        full_dates
    } else {
        ["7D", "30D", "90D", "1Y", "All"]
    };
    let fixed = [
        width(&graph),
        width(&metric),
        width(&axis),
        FILTER_WIDTH,
        width(&dates),
    ];
    let wide = fixed.iter().sum::<f32>() + GAP * 4.0 <= ui.available_width();
    let right_width = fixed[4];
    let left = |ui: &mut Ui, controls: &mut Controls, breakdown: &mut TrendBreakdown| {
        wrap_group(ui, fixed[0]);
        let (graph_rect, next) = strip(
            ui,
            "graph",
            graph,
            usize::from(controls.graph == Graph::Candles),
            &font,
        );
        if let Some(next) = next {
            controls.graph = [Graph::Bars, Graph::Candles][next];
        }
        wrap_group(ui, fixed[1]);
        let (metric_rect, next) = strip(ui, "metric", metric, usize::from(controls.pricing), &font);
        if let Some(next) = next {
            controls.pricing = next == 1;
        }
        wrap_group(ui, fixed[2] + GAP + fixed[3]);
        let (axis_rect, filter_rect) = ui
            .horizontal(|ui| {
                let (axis_rect, next) = strip(
                    ui,
                    "axis",
                    axis,
                    usize::from(*breakdown == TrendBreakdown::Model),
                    &font,
                );
                if let Some(next) = next {
                    *breakdown = [TrendBreakdown::Tool, TrendBreakdown::Model][next];
                }
                let (label, search, picks) = controls.series_filter(*breakdown);
                let caption = if picks.len() == 1 {
                    let id = picks.first().expect("one selected series");
                    if *breakdown == TrendBreakdown::Model {
                        model_label(aliases, id)
                    } else {
                        Tool::ALL
                            .into_iter()
                            .find(|tool| tool.id() == id)
                            .map_or(id.as_str(), |tool| tool.name())
                    }
                    .to_owned()
                } else if picks.is_empty() {
                    format!("All {label}")
                } else {
                    format!("{} selected", picks.len())
                };
                let filter_rect = ui
                    .allocate_ui_with_layout(
                        vec2(FILTER_WIDTH, HEIGHT),
                        Layout::left_to_right(Align::Center),
                        |ui| filter(ui, &caption, search, picks, options),
                    )
                    .response
                    .rect;
                (axis_rect, filter_rect)
            })
            .inner;
        [graph_rect, metric_rect, axis_rect, filter_rect]
    };
    let right = |ui: &mut Ui, period: &mut Period, extended: &mut Option<ExtendedRange>| {
        let active = match *extended {
            Some(ExtendedRange::Last90) => 2,
            Some(ExtendedRange::Last365) => 3,
            Some(ExtendedRange::All) => 4,
            None => usize::from(*period != Period::Last7),
        };
        let (rect, next) = strip(ui, "range", dates, active, &font);
        match next {
            Some(0) => {
                *period = Period::Last7;
                *extended = None;
            }
            Some(1) => {
                *period = Period::Last30;
                *extended = None;
            }
            Some(2) => *extended = Some(ExtendedRange::Last90),
            Some(3) => *extended = Some(ExtendedRange::Last365),
            Some(4) => *extended = Some(ExtendedRange::All),
            _ => (),
        }
        rect
    };
    let ([graph, metric, axis, filter], range) = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            if wide {
                ui.horizontal(|ui| {
                    let groups = left(ui, controls, breakdown);
                    ui.add_space((ui.available_width() - right_width - GAP).max(0.0));
                    let range = right(ui, period, &mut controls.extended);
                    (groups, range)
                })
                .inner
            } else {
                let groups = ui
                    .horizontal_wrapped(|ui| left(ui, controls, breakdown))
                    .inner;
                let range = ui
                    .horizontal(|ui| {
                        ui.add_space((ui.available_width() - right_width - GAP).max(0.0));
                        right(ui, period, &mut controls.extended)
                    })
                    .inner;
                (groups, range)
            }
        })
        .inner;
    Geometry {
        groups: [graph, metric, axis, filter, range],
    }
}

fn filter(
    ui: &mut Ui,
    caption: &str,
    query: &mut String,
    picks: &mut BTreeSet<String>,
    options: &[(String, String)],
) {
    let trigger = ui.add_sized(
        [FILTER_WIDTH, 25.0],
        Button::selectable(!picks.is_empty(), format!("{caption} ⌄")).truncate(),
    );
    let opened = trigger.clicked();
    let popup = egui::Popup::menu(&trigger)
        .width(280.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .accessible_name("Filter trends")
        .show(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text("Search options")
                    .margin(vec2(8.0, 6.0))
                    .desired_width(f32::INFINITY),
            );
            if opened {
                search.request_focus();
            }
            let needle = query.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(235.0)
                .show(ui, |ui| {
                    let mut found = false;
                    for (label, value) in options {
                        if !label.to_lowercase().contains(&needle)
                            && !value.to_lowercase().contains(&needle)
                        {
                            continue;
                        }
                        found = true;
                        let mut set = picks.contains(value);
                        if ui.checkbox(&mut set, label).changed() {
                            if set {
                                picks.insert(value.clone());
                            } else {
                                picks.remove(value);
                            }
                        }
                    }
                    if !found {
                        ui.small("No matching entries");
                    }
                });
            ui.horizontal(|ui| {
                let clear = ui.add_enabled(!picks.is_empty(), Button::new("Clear selection"));
                if clear.clicked() {
                    picks.clear();
                    search.request_focus();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Done").clicked() {
                        ui.close();
                    }
                });
            });
        });
    if popup.is_none() {
        query.clear();
    }
}

fn wrap_group(ui: &mut Ui, width: f32) {
    if ui.layout().main_wrap() && ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
}

fn label_width(ui: &Ui, label: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_owned(), font.clone(), ui.visuals().text_color())
        .size()
        .x
        .ceil()
        + PAD * 2.0
}

fn strip_width(ui: &Ui, labels: &[&str], font: &FontId) -> f32 {
    labels
        .iter()
        .map(|label| label_width(ui, label, font))
        .sum::<f32>()
        + 6.0
}

fn strip<const N: usize>(
    ui: &mut Ui,
    id: &'static str,
    labels: [&str; N],
    active: usize,
    font: &FontId,
) -> (Rect, Option<usize>) {
    let tint = ui.visuals().text_color();
    let response = egui::Frame::new()
        .inner_margin(2)
        .corner_radius(9)
        .fill(tint.gamma_multiply(0.045))
        .stroke(Stroke::new(1.0, tint.gamma_multiply(0.085)))
        .show(ui, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let available = (ui.available_width() - 2.0).max(1.0);
                let measured = labels.map(|label| label_width(ui, label, font));
                let scale = (available / measured.iter().sum::<f32>()).min(1.0);
                let mut next = None;
                for (index, label) in labels.into_iter().enumerate() {
                    let button = ui
                        .push_id((id, index), |ui| {
                            let selected = active == index;
                            let alpha = if selected { 1.0 } else { 0.62 };
                            let text = RichText::new(label)
                                .font(font.clone())
                                .color(tint.gamma_multiply(alpha));
                            let mut button = Button::selectable(selected, text)
                                .frame_when_inactive(false)
                                .truncate();
                            if selected {
                                button = button
                                    .fill(tint.gamma_multiply(0.11))
                                    .stroke(Stroke::new(1.0, tint.gamma_multiply(0.13)));
                            }
                            ui.add_sized([measured[index] * scale, HEIGHT - 6.0], button)
                        })
                        .inner;
                    if button.clicked() {
                        next = Some(index);
                    }
                }
                next
            })
            .inner
        });
    (response.response.rect, response.inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, pos2};

    fn draw(
        ctx: &Context,
        width: f32,
        controls: &mut Controls,
        period: &mut Period,
        axis: &mut TrendBreakdown,
        pointer: Option<Pos2>,
    ) -> Geometry {
        let events = pointer.map_or_else(Vec::new, |pos| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ]
        });
        let mut geometry = None;
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 700.0))),
                events,
                ..RawInput::default()
            },
            |ui| {
                geometry = Some(show(controls, ui, period, axis, &Aliases::default(), &[]));
            },
        );
        output.textures_delta.clear();
        geometry.unwrap()
    }

    #[test]
    fn wide_toolbar_groups_are_ordered_and_narrow_ranges_wrap_as_one_group() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            for width in [900.0, 600.0, 425.0] {
                let ctx = Context::default();
                ctx.set_theme(theme);
                let mut controls = Controls::default();
                let mut period = Period::Last30;
                let mut axis = TrendBreakdown::Tool;
                let layout = draw(&ctx, width, &mut controls, &mut period, &mut axis, None);
                let [mode, metric, breakdown, filter, dates] = layout.groups;
                assert!(
                    layout.groups.iter().all(|rect| rect.left() >= 0.0
                        && rect.right() <= width
                        && rect.width() > 0.0),
                    "{layout:?}"
                );
                assert!(
                    mode.left() < metric.left()
                        && (metric.left() < breakdown.left() || metric.bottom() < breakdown.top())
                        && breakdown.left() < filter.left()
                        && (breakdown.center().y - filter.center().y).abs() < 4.0,
                    "{layout:?}"
                );
                assert!(dates.right() > width - 20.0, "{layout:?}");
                if width == 900.0 {
                    assert!(
                        (mode.center().y - dates.center().y).abs() < 4.0
                            && filter.right() < dates.left(),
                        "{layout:?}"
                    );
                } else {
                    assert!(filter.bottom() < dates.top(), "{layout:?}");
                }
            }
        }
    }

    #[test]
    fn date_metric_and_breakdown_buttons_keep_independent_state() {
        let ctx = Context::default();
        let mut controls = Controls::default();
        let mut period = Period::Last30;
        let mut axis = TrendBreakdown::Tool;
        let start = draw(&ctx, 900.0, &mut controls, &mut period, &mut axis, None);
        let click =
            |rect: Rect, fraction| pos2(rect.left() + rect.width() * fraction, rect.center().y);
        for (group, fraction) in [(4, 0.51), (1, 0.78), (2, 0.77)] {
            draw(
                &ctx,
                900.0,
                &mut controls,
                &mut period,
                &mut axis,
                Some(click(start.groups[group], fraction)),
            );
        }
        assert_eq!(controls.extended, Some(ExtendedRange::Last90));
        assert!(controls.pricing);
        assert_eq!(axis, TrendBreakdown::Model);
        draw(
            &ctx,
            900.0,
            &mut controls,
            &mut period,
            &mut axis,
            Some(click(start.groups[4], 0.29)),
        );
        assert_eq!(period, Period::Last30);
        assert!(controls.extended.is_none());
        assert!(controls.pricing);
        assert_eq!(axis, TrendBreakdown::Model);

        let narrow = draw(&ctx, 425.0, &mut controls, &mut period, &mut axis, None);
        draw(
            &ctx,
            425.0,
            &mut controls,
            &mut period,
            &mut axis,
            Some(click(narrow.groups[4], 0.94)),
        );
        assert_eq!(controls.extended, Some(ExtendedRange::All));
        assert!(controls.pricing);
        assert_eq!(axis, TrendBreakdown::Model);
    }
    #[test]
    fn large_labels_wrap_the_filter_with_its_breakdown_controls() {
        let ctx = Context::default();
        ctx.all_styles_mut(|style| {
            style
                .text_styles
                .insert(egui::TextStyle::Small, FontId::proportional(20.0));
        });
        let mut controls = Controls::default();
        let mut period = Period::Last30;
        let mut axis = TrendBreakdown::Tool;
        let layout = draw(&ctx, 425.0, &mut controls, &mut period, &mut axis, None);
        let [_, metric, breakdown, filter, dates] = layout.groups;
        assert!(
            metric.bottom() < breakdown.top() && breakdown.right() < filter.left(),
            "{layout:?}"
        );
        assert!(
            filter.bottom() < dates.top()
                && layout.groups.iter().all(|group| group.right() <= 425.0),
            "{layout:?}"
        );
    }
}
