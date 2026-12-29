use super::super::{dashboard_drawer as drawer, model_label, search_field::clear_on_escape};
use super::{Aliases, Controls, ExtendedRange, Graph, Period, TrendBreakdown};
use crate::desktop_locale::{self, Text, fill, phrase};
use crate::desktop_look::{Look, bold_font, icons, rows};
use crate::usage::Tool;
use eframe::egui::{self, Align, Button, Layout, Rect, Sense, Ui, vec2};
use std::collections::BTreeSet;

const GAP: f32 = 8.0;
const LABEL: f32 = 11.0;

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
    let language = desktop_locale::language(ui);
    let graphs = [
        (Graph::Bars, phrase(ui, "Bars")),
        (Graph::Candles, phrase(ui, "K-line")),
    ];
    let metrics = [
        (false, language.text(Text::DashboardActivityTokens)),
        (true, language.text(Text::DashboardActivityCost)),
    ];
    let axes = [
        (TrendBreakdown::Tool, language.text(Text::DashboardByTool)),
        (TrendBreakdown::Model, language.text(Text::DashboardByModel)),
    ];
    let ranges = [
        (Period::Last7, None),
        (Period::Last30, None),
        (Period::Last30, Some(ExtendedRange::Last90)),
        (Period::Last30, Some(ExtendedRange::Last365)),
        (Period::Last30, Some(ExtendedRange::All)),
    ];
    let all = phrase(ui, "All");
    let long = ["7 days", "30 days", "90 days", "1 year"].map(|name| phrase(ui, name));
    let mut names = [long[0], long[1], long[2], long[3], all];
    if rows::segments_width(ui, LABEL, names) > ui.available_width() {
        names = ["7D", "30D", "90D", "1Y", all];
    }
    let dates = std::array::from_fn::<_, 5, _>(|index| (ranges[index], names[index]));
    let mut range = match *period {
        Period::Last7 if controls.extended.is_none() => ranges[0],
        _ => (Period::Last30, controls.extended),
    };
    let caption = caption(ui, controls, *breakdown, aliases);
    let filter_width = (rows::text_width(ui, &caption) + 36.0).clamp(96.0, 150.0);

    let groups = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let (_, graph) = rows::placed_segments(ui, LABEL, &mut controls.graph, &graphs);
        let (_, metric) = rows::placed_segments(ui, LABEL, &mut controls.pricing, &metrics);
        let names = axes.map(|(_, name)| name);
        let pair = rows::segments_width(ui, LABEL, names) + GAP + filter_width;
        if ui.available_size_before_wrap().x < pair {
            ui.end_row();
        }
        let (_, axis) = rows::placed_segments(ui, LABEL, breakdown, &axes);
        let (_, search, picks) = controls.series_filter(*breakdown);
        let filter = filter(ui, &caption, filter_width, search, picks, options);
        let names = dates.map(|(_, name)| name);
        rows::push_right(ui, rows::segments_width(ui, LABEL, names));
        let (chosen, place) = rows::placed_segments(ui, LABEL, &mut range, &dates);
        if chosen {
            controls.extended = range.1;
            if range.1.is_none() {
                *period = range.0;
            }
        }
        [graph, metric, axis, filter, place]
    });
    Geometry {
        groups: groups.inner,
    }
}

/// What the filter keeps.
fn caption(
    ui: &Ui,
    controls: &mut Controls,
    breakdown: TrendBreakdown,
    aliases: &Aliases,
) -> String {
    let by_model = breakdown == TrendBreakdown::Model;
    let (_, _, picks) = controls.series_filter(breakdown);
    let first = picks.first().map(String::as_str);
    match (picks.len(), first) {
        (0, _) | (_, None) if by_model => phrase(ui, "All models").to_owned(),
        (0, _) | (_, None) => phrase(ui, "All tools").to_owned(),
        (1, Some(id)) if by_model => model_label(aliases, id).to_owned(),
        (1, Some(id)) => {
            let tool = Tool::ALL.into_iter().find(|tool| tool.id() == id);
            tool.map_or(id, |tool| tool.name()).to_owned()
        }
        (count, _) => fill(ui, "{count} selected", &[("count", &count)]),
    }
}

fn filter(
    ui: &mut Ui,
    caption: &str,
    width: f32,
    query: &mut String,
    picks: &mut BTreeSet<String>,
    options: &[(String, String)],
) -> Rect {
    let (rect, trigger) = ui.allocate_exact_size(vec2(width, 31.0), Sense::click());
    trigger.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, caption));
    let look = Look::of(ui);
    rows::segment_strip(ui, rect);
    if trigger.has_focus() {
        let ring = (1.5, look.accent);
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect_stroke(rect, 9, ring, inside);
    }
    let at = rect.left_center() + vec2(10.0, 0.0);
    let left = egui::Align2::LEFT_CENTER;
    drawer::text(
        ui,
        at,
        left,
        caption,
        bold_font(ui, LABEL),
        look.text,
        width - 34.0,
    );
    let chevron = rect.right_center() - vec2(13.0, 0.0);
    let chevron = Rect::from_center_size(chevron, vec2(12.0, 12.0));
    icons::paint(ui.painter(), icons::CHEVRON_DOWN, chevron, look.text);
    let opened = trigger.clicked();
    let search_id = trigger.id.with("search");
    let cleared = clear_on_escape(ui, search_id, query);
    let title = phrase(ui, "Filter trends");
    let popup = egui::Popup::menu(&trigger)
        .width(280.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .accessible_name(title)
        .frame(egui::Frame::popup(ui.style()).inner_margin(8))
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let line = egui::Stroke::new(1.0, look.line(0.18));
            let search = ui.add(
                rows::text_edit(query)
                    .id(search_id)
                    .hint_text(phrase(ui, "Search options"))
                    .desired_width(f32::INFINITY),
            );
            if !search.has_focus() {
                let inside = egui::StrokeKind::Inside;
                ui.painter().rect_stroke(search.rect, 7, line, inside);
            }
            if opened || cleared {
                search.request_focus();
            }
            let needle = query.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(235.0)
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 20.0;
                    let mut found = false;
                    for (label, value) in options {
                        let tool = Tool::ALL.into_iter().find(|tool| tool.id() == value);
                        let names = [
                            label.as_str(),
                            value,
                            tool.map_or("", |tool| tool.search_name()),
                        ];
                        if !names
                            .iter()
                            .any(|name| name.to_lowercase().contains(&needle))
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
                        ui.label(phrase(ui, "No matching entries"));
                    }
                });
            ui.horizontal(|ui| {
                let clear = Button::new(phrase(ui, "Clear selection"));
                let clear = ui.add_enabled(!picks.is_empty(), clear);
                if clear.clicked() {
                    picks.clear();
                    search.request_focus();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(phrase(ui, "Done")).clicked() {
                        ui.close();
                    }
                });
            });
        });
    if popup.is_none() {
        query.clear();
    }
    rect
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
}
