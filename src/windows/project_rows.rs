use super::{appearance::Palette, detail_tokens};
use crate::{desktop_locale, desktop_ui::format_tokens, projects::Project, usage::Tool};
use eframe::egui::{self, Align, Color32, Layout, Rect, Response, RichText, TextStyle, Ui};
use std::ops::Range;

const BAR_HEIGHT: f32 = 6.0;
const ROW_FOOTER: f32 = 13.0;

pub(super) fn row_height(ui: &Ui) -> f32 {
    heading_height(ui) + ui.spacing().item_spacing.y + BAR_HEIGHT + ROW_FOOTER
}

fn heading_height(ui: &Ui) -> f32 {
    ui.text_style_height(&TextStyle::Body) + ui.text_style_height(&TextStyle::Small) + 8.0
}

pub(super) fn show(
    ui: &mut Ui,
    project: &Project,
    title: &str,
    estimate: &str,
    selected: bool,
    peak: u64,
) -> Response {
    let height = heading_height(ui);
    let palette = Palette::workspace(ui);
    let width = ui.available_width().max(0.0);
    let tokens = project.tokens.total();
    let mode = detail_tokens::Mode::read(ui);
    let count = mode.count(tokens, desktop_locale::language(ui));
    let count = RichText::new(count).monospace();
    let cost = RichText::new(estimate).small().color(palette.secondary);
    let measure = |text: RichText| {
        egui::WidgetText::from(text)
            .into_galley(ui, Some(egui::TextWrapMode::Extend), width, TextStyle::Body)
            .size()
            .x
    };
    let metrics_width = (measure(count.clone()).max(measure(cost.clone())) + 4.0).min(width * 0.5);
    let (head, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let (track, _) = ui.allocate_exact_size(egui::vec2(width, BAR_HEIGHT), egui::Sense::hover());
    let pointer = ui.interact(
        head.union(track),
        ui.scope_id().with(("project-result-row", &project.key)),
        egui::Sense::CLICK,
    );
    let metrics_left = head.right() - metrics_width;
    let title_rect = Rect::from_min_max(
        head.min,
        egui::pos2(
            (metrics_left - ui.spacing().item_spacing.x).max(head.left()),
            head.bottom(),
        ),
    );
    let mut name_ui = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(ui.scope_id().with(("project-result-name", &project.key)))
            .max_rect(title_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    name_ui.set_clip_rect(ui.clip_rect().intersect(title_rect));
    let mark_id = egui::IdSalt::new("project-folder");
    let name = egui::Button::new((
        egui::Atom::custom(mark_id, [12.0, 10.0]),
        RichText::new(title).monospace(),
        egui::Atom::grow(),
    ))
    .min_size(title_rect.size())
    .frame_when_inactive(selected)
    .selected(selected)
    .truncate()
    .atom_ui(&mut name_ui);
    if let Some(rect) = name.rect(mark_id) {
        let min = rect.min + egui::vec2(1.0, 2.0);
        let point = |x, y| min + egui::vec2(x, y);
        name_ui.painter().add(egui::Shape::closed_line(
            vec![
                point(0.0, 0.0),
                point(4.0, 0.0),
                point(5.0, 1.5),
                point(9.0, 1.5),
                point(9.0, 7.0),
                point(0.0, 7.0),
            ],
            egui::Stroke::new(1.0, palette.secondary),
        ));
    }
    let row = name.response;
    row.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            selected,
            format!("{title}, {} tokens, {estimate}", format_tokens(tokens)),
        )
    });

    let metrics_rect = Rect::from_min_max(egui::pos2(metrics_left, head.top() + 2.0), head.max);
    let mut metrics = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(ui.scope_id().with(("project-result-metrics", &project.key)))
            .max_rect(metrics_rect)
            .layout(Layout::top_down(Align::Max)),
    );
    metrics.set_clip_rect(ui.clip_rect().intersect(metrics_rect));
    metrics.spacing_mut().item_spacing.y = 2.0;
    let mut count = egui::Label::new(count).truncate().selectable(false);
    if mode.enabled() {
        count = count.sense(egui::Sense::click());
    }
    let count = metrics.add(count);
    if mode.enabled() {
        mode.decorate(&metrics, count, || format_tokens(tokens))
            .on_hover_text(mode.hint());
    }
    metrics
        .add(egui::Label::new(cost).truncate().selectable(false))
        .on_hover_text(estimate);

    draw_bar(ui, track, project, peak, palette);
    let y = track.bottom() + 8.0;
    ui.painter().hline(
        track.x_range(),
        y,
        egui::Stroke::new(1.0, palette.secondary.gamma_multiply(0.13)),
    );
    ui.add_space(ROW_FOOTER);
    row | pointer
}

fn tool_spans(project: &Project, peak: u64) -> Vec<(Option<Tool>, Range<f32>)> {
    let total = project.tokens.total();
    let peak = peak.max(total).max(1);
    let mut tools: Vec<_> = project
        .tools
        .iter()
        .map(|(&tool, tokens)| (Some(tool), tokens.total()))
        .collect();
    let attributed = tools
        .iter()
        .map(|(_, tokens)| *tokens)
        .fold(0, u64::saturating_add);
    tools.push((None, total.saturating_sub(attributed)));
    tools.sort_unstable_by(|(left_tool, left), (right_tool, right)| {
        right.cmp(left).then_with(|| left_tool.cmp(right_tool))
    });

    let at = |count| (count as f64 / peak as f64) as f32;
    let mut offset = 0_u64;
    tools
        .into_iter()
        .filter_map(|(tool, tokens)| {
            let end = offset.saturating_add(tokens).min(total);
            let span = (end > offset).then(|| (tool, at(offset)..at(end)));
            offset = end;
            span
        })
        .collect()
}

fn draw_bar(ui: &Ui, track: Rect, project: &Project, peak: u64, palette: Palette) {
    let painter = ui.painter();
    painter.rect_filled(track, 3.0, palette.secondary.gamma_multiply(0.22));
    let spans = tool_spans(project, peak);
    let Some((_, last)) = spans.last() else {
        return;
    };
    let x = |fraction| track.left() + track.width() * fraction;
    let fill_width = track.width() * last.end;
    let color =
        |tool: Option<Tool>| tool.map_or(palette.secondary, |tool| palette.tool_color(tool));

    for (index, (tool, span)) in spans.iter().enumerate() {
        let left = x(span.start);
        let right = x(span.end);
        let radius = ((right - left) * 0.5).min(3.0) as u8;
        let start = if index == 0 { radius } else { 0 };
        let end = if index + 1 == spans.len() { radius } else { 0 };
        let rect = Rect::from_min_max(
            egui::pos2(left, track.top()),
            egui::pos2(right, track.bottom()),
        );
        painter.rect_filled(
            rect,
            egui::CornerRadius {
                nw: start,
                sw: start,
                ne: end,
                se: end,
            },
            color(*tool),
        );
    }

    let mut blends = egui::Mesh::default();
    for pair in spans.windows(2) {
        let [(left_tool, left), (right_tool, right)] = pair else {
            continue;
        };
        let center = x(left.end);
        let blend = (fill_width * 0.015)
            .min(track.width() * (left.end - left.start) * 0.5)
            .min(track.width() * (right.end - right.start) * 0.5);
        let start = (center - blend).max(track.left() + 3.0);
        let end = (center + blend).min(track.left() + fill_width - 3.0);
        if end > start {
            blend_quad(
                &mut blends,
                start,
                end,
                track,
                color(*left_tool),
                color(*right_tool),
            );
        }
    }
    if !blends.is_empty() {
        painter.add(egui::Shape::mesh(blends));
    }
}

fn blend_quad(
    mesh: &mut egui::Mesh,
    left: f32,
    right: f32,
    track: Rect,
    from: Color32,
    to: Color32,
) {
    let first = mesh.vertices.len() as u32;
    mesh.colored_vertex(egui::pos2(left, track.top()), from);
    mesh.colored_vertex(egui::pos2(right, track.top()), to);
    mesh.colored_vertex(egui::pos2(right, track.bottom()), to);
    mesh.colored_vertex(egui::pos2(left, track.bottom()), from);
    mesh.add_triangle(first, first + 1, first + 2);
    mesh.add_triangle(first, first + 2, first + 3);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Tokens;

    #[test]
    fn project_focus_id_is_independent_of_visible_rows() {
        let context = egui::Context::default();
        let target = Project::new(Some("target".into()), "Target".into());
        let other = Project::new(Some("other".into()), "Other".into());
        let run = |leading_row| {
            let mut id = None;
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                if leading_row {
                    show(ui, &other, &other.name, "$0.00", false, 1);
                }
                id = Some(show(ui, &target, &target.name, "$0.00", false, 1).id);
            });
            output.textures_delta.clear();
            id.unwrap()
        };
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn row_click_and_compact_count_toggle_are_independent() {
        let context = egui::Context::default();
        detail_tokens::configure(&context, true, detail_tokens::Units::Western);
        let mut project = Project::new(Some("example".into()), "Example".into());
        project.tokens.input = 1_400;
        let run = |events| {
            let mut result = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 550.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let row = show(ui, &project, &project.name, "$0.12", false, 1_400);
                    let points = [
                        row.rect.right_top() + egui::vec2(-6.0, 8.0),
                        row.rect.right_top()
                            + egui::vec2(-6.0, 10.0 + ui.text_style_height(&TextStyle::Body)),
                    ];
                    detail_tokens::finish_frame(ui.ctx());
                    let text = detail_tokens::Mode::read(ui)
                        .count(project.tokens.total(), desktop_locale::language(ui));
                    result = Some((row.clicked(), text, points));
                },
            );
            output.textures_delta.clear();
            result.unwrap()
        };
        let click = |position| {
            let button = |pressed| egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = run(vec![egui::Event::PointerMoved(position), button(true)]);
            run(vec![button(false)])
        };

        let (_, initial, [count, cost]) = run(Vec::new());
        assert_eq!(initial, "1.4K");
        let (selected, toggled, _) = click(count);
        assert!(!selected);
        assert_eq!(toggled, "1,400");
        let (selected, after_cost, _) = click(cost);
        assert!(selected);
        assert_eq!(after_cost, "1,400");

        detail_tokens::configure(&context, false, detail_tokens::Units::Western);
        let (_, _, [count, _]) = run(Vec::new());
        assert!(click(count).0);
    }

    #[test]
    fn scales_project_tools_against_the_largest_row() {
        let mut mixed = Project::new(None, "Mixed".into());
        mixed
            .add(
                Tool::Codex,
                "codex".into(),
                None,
                Tokens {
                    input: 140,
                    ..Default::default()
                },
            )
            .unwrap();
        mixed
            .add(
                Tool::Claude,
                "claude".into(),
                None,
                Tokens {
                    input: 210,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            tool_spans(&mixed, 350),
            [
                (Some(Tool::Claude), 0.0..0.6),
                (Some(Tool::Codex), 0.6..1.0)
            ]
        );

        let mut half = Project::new(None, "Half".into());
        assert!(tool_spans(&half, 350).is_empty());
        half.add(
            Tool::Codex,
            "codex".into(),
            None,
            Tokens {
                input: 140,
                ..Default::default()
            },
        )
        .unwrap();
        half.tokens.input = 175;
        assert_eq!(
            tool_spans(&half, 350),
            [(Some(Tool::Codex), 0.0..0.4), (None, 0.4..0.5)]
        );
    }
}
