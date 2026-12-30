use super::{
    detail_tokens, device_icons, display_options::Options, motion, overflow_text,
    project_shares::Share,
};
use crate::desktop_look::{Look, icons, outlined, scaled};
use crate::{desktop_locale, projects::Project};
use eframe::egui::{self, Align, Color32, Layout, Rect, Response, RichText, TextStyle, Ui};
use std::hash::Hash;
use std::ops::Range;
use std::sync::Arc;

const BAR_HEIGHT: f32 = 6.0;
pub(super) const ROW_FOOTER: f32 = 15.0;

pub(super) fn row_height(ui: &Ui) -> f32 {
    heading_height(ui) + ui.spacing().item_spacing.y + BAR_HEIGHT + ROW_FOOTER
}

fn heading_height(ui: &Ui) -> f32 {
    ui.text_style_height(&TextStyle::Body) + ui.text_style_height(&TextStyle::Small) + 8.0
}

pub(super) const BADGE_PADDING: egui::Vec2 = egui::vec2(5.0, 1.0);

pub(super) fn badge(ui: &Ui, text: &str) -> Arc<egui::Galley> {
    let text = RichText::new(text.to_uppercase()).size(scaled(ui, 9.0));
    egui::WidgetText::from(text.color(Look::of(ui).muted)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Small,
    )
}

/// Draws a [`badge`] whose left edge is centered on `at`.
pub(super) fn paint_badge(ui: &Ui, at: egui::Pos2, badge: Arc<egui::Galley>, look: Look) {
    let size = badge.size() + BADGE_PADDING * 2.0;
    let rect = egui::Align2::LEFT_CENTER.anchor_size(at, size);
    let line = egui::Stroke::new(1.0, look.line(0.13));
    ui.painter()
        .rect_stroke(rect, 5, line, egui::StrokeKind::Inside);
    ui.painter()
        .galley(rect.min + BADGE_PADDING, badge, look.muted);
}

/// A row with a mark, a name, tokens, a cost and a bar, for one project or one device.
pub(super) struct Row<'a> {
    /// The operating system of a device. A project has none and shows a folder.
    pub(super) system: Option<&'a str>,
    pub(super) title: &'a str,
    /// A short tag after the name.
    pub(super) badge: Option<&'a str>,
    /// `None` when the device did not report the range.
    pub(super) tokens: Option<u64>,
    pub(super) cost: &'a str,
    pub(super) expanded: bool,
    pub(super) quiet: bool,
    pub(super) spans: &'a [(Color32, Range<f32>)],
    /// What the row says to a screen reader.
    pub(super) name: String,
    pub(super) description: Option<&'a str>,
}

impl Row<'_> {
    /// `key` stays the same while the row moves.
    pub(super) fn show(self, ui: &mut Ui, key: impl Hash + std::fmt::Debug) -> Response {
        const TEXT: f32 = 18.0;
        let look = Look::of(ui);
        // One step larger than the text around it.
        let size = TextStyle::Body.resolve(ui.style()).size * 12.0 / 11.0;
        let width = ui.available_width().max(0.0);
        let mode = detail_tokens::Mode::read(ui);
        let main = if self.quiet { look.muted } else { look.text };
        let language = desktop_locale::language(ui);
        let count = self.tokens.map(|tokens| mode.count(tokens, language));
        let count = count.unwrap_or_else(|| "—".into());
        let count = RichText::new(count).size(size).color(main);
        let cost = RichText::new(self.cost).small().color(look.muted);
        let measure = |ui: &Ui, text: RichText| {
            egui::WidgetText::from(text)
                .into_galley(ui, Some(egui::TextWrapMode::Extend), width, TextStyle::Body)
                .size()
                .x
        };
        let metrics_width =
            (measure(ui, count.clone()).max(measure(ui, cost.clone())) + 4.0).min(width * 0.5);
        const CLOSER: f32 = 3.0;
        let height = heading_height(ui) - CLOSER;
        let (head, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let (track, _) =
            ui.allocate_exact_size(egui::vec2(width, BAR_HEIGHT), egui::Sense::hover());
        let id = ui.scope_id().with(("breakdown-row", &key));
        let row = ui.interact(head.union(track), id, egui::Sense::click());
        row.widget_info(|| {
            let role = egui::Role::DisclosureTriangle;
            egui::WidgetInfo::labeled(role, ui.is_enabled(), &self.name)
        });
        ui.ctx().accesskit_node_builder(row.id, |node| {
            if let Some(text) = self.description {
                node.set_description(text);
            }
            node.set_expanded(self.expanded);
        });

        let mark = Rect::from_center_size(
            head.left_center() + egui::vec2(6.0, 0.0),
            egui::Vec2::splat(12.0),
        );
        match self.system {
            Some(_) if !Options::of(ui.ctx()).tool_icons => {
                ui.painter().circle_filled(mark.center(), 4.0, look.accent);
            }
            Some(system) => {
                let center = mark.center() - egui::vec2(1.0, 0.0);
                device_icons::paint_system(ui, system, center, 10.0, main);
            }
            None => icons::paint(ui.painter(), icons::PROJECTS, mark, main),
        }
        let metrics_left = head.right() - metrics_width;
        let badge = self.badge.map(|text| badge(ui, text));
        let tag = badge.as_ref().map_or(0.0, |badge| badge.size().x + 18.0);
        let mut name = head.with_min_x((head.left() + TEXT).min(metrics_left));
        name.max.x = (metrics_left - ui.spacing().item_spacing.x - tag).max(name.left());
        let title = RichText::new(self.title).size(size).color(main);
        overflow_text::inside(ui, name, title.clone());
        if let Some(badge) = badge {
            let left = name.left() + measure(ui, title).min(name.width()) + 8.0;
            paint_badge(ui, egui::pos2(left, head.center().y), badge, look);
        }

        let metrics_rect = Rect::from_min_max(
            egui::pos2(metrics_left, head.top() + 2.0 - CLOSER / 2.0),
            head.max,
        );
        let mut metrics = ui.new_child(
            egui::UiBuilder::new()
                .scope_id(id.with("metrics"))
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
        if let Some(tokens) = self.tokens.filter(|_| mode.enabled()) {
            mode.decorate(&metrics, count, |language| language.count(tokens))
                .on_hover_text(mode.hint(ui));
        }
        metrics.add(egui::Label::new(cost).truncate().selectable(false));

        let length = self.spans.last().map_or(0.0, |(_, span)| span.end);
        let shown = motion::bar(ui, &key, length, motion::watched(ui));
        draw_bar(
            ui,
            track,
            self.spans,
            shown / length.max(f32::EPSILON),
            look,
        );
        if !self.expanded {
            draw_rule(ui, track.x_range(), track.bottom() + 10.0);
        }
        if outlined(&row) {
            let ring = egui::Stroke::new(1.0, look.tint(look.accent, 0.5));
            let around = head.union(track).expand2(egui::vec2(0.0, 2.0));
            ui.painter()
                .rect_stroke(around, 5, ring, egui::StrokeKind::Inside);
        }
        ui.add_space(ROW_FOOTER);
        row
    }
}

pub(super) fn show(
    ui: &mut Ui,
    project: &Project,
    title: &str,
    estimate: &str,
    selected: bool,
    peak: u64,
    shares: &[Share<'_>],
) -> Response {
    let tokens = project.tokens.total();
    let sessions = project.session_count();
    Row {
        system: None,
        title,
        badge: None,
        tokens: Some(tokens),
        cost: estimate,
        expanded: selected,
        quiet: false,
        spans: &share_spans(shares, peak.max(tokens)),
        name: format!(
            "{title}, {} tokens, {estimate}, {sessions} sessions",
            desktop_locale::language(ui).count(tokens)
        ),
        description: project.key.as_deref().filter(|key| *key != title),
    }
    .show(ui, &project.key)
}

pub(super) fn draw_rule(ui: &Ui, width: impl Into<egui::Rangef>, y: f32) {
    ui.painter()
        .hline(width, y, egui::Stroke::new(1.0, Look::of(ui).line(0.06)));
}

/// Each part of a bar. A bar with any usage stays visible beside a much longer one.
pub(super) fn share_spans(shares: &[Share<'_>], peak: u64) -> Vec<(Color32, Range<f32>)> {
    let total: u64 = shares.iter().map(|share| share.tokens).sum();
    let whole = (total as f64 / peak.max(1) as f64).max(0.02);
    let at = |amount| (amount as f64 / total.max(1) as f64 * whole) as f32;
    let mut start = 0;
    shares
        .iter()
        .map(|share| {
            let end = start + share.tokens;
            let span = (share.color, at(start)..at(end));
            start = end;
            span
        })
        .collect()
}

/// `grown` is the part of the whole bar that has appeared so far.
fn draw_bar(ui: &Ui, track: Rect, spans: &[(Color32, Range<f32>)], grown: f32, look: Look) {
    let painter = ui.painter();
    painter.rect_filled(track, 3.0, look.tint(look.sunken, 0.46));
    let Some((_, last)) = spans.last() else {
        return;
    };
    let track_width = track.width() * grown;
    let x = |fraction| track.left() + track_width * fraction;
    let fill_width = track_width * last.end;

    for (index, (color, span)) in spans.iter().enumerate() {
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
            *color,
        );
    }

    let mut blends = egui::Mesh::default();
    for pair in spans.windows(2) {
        let [(left_color, left), (right_color, right)] = pair else {
            continue;
        };
        let center = x(left.end);
        let blend = (fill_width * 0.015)
            .min(track_width * (left.end - left.start) * 0.5)
            .min(track_width * (right.end - right.start) * 0.5);
        let start = (center - blend).max(track.left() + 3.0);
        let end = (center + blend).min(track.left() + fill_width - 3.0);
        if end > start {
            blend_quad(&mut blends, start, end, track, *left_color, *right_color);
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

pub(super) fn detail_step(ui: &Ui) -> f32 {
    ui.text_style_height(&TextStyle::Small) + 8.0
}

pub(super) struct Viewport {
    row_step: f32,
    detail_step: f32,
    len: usize,
    expansion: Option<(usize, usize)>,
}

impl Viewport {
    pub(super) fn new(
        row_step: f32,
        detail_step: f32,
        len: usize,
        expansion: Option<(usize, usize)>,
    ) -> Self {
        Self {
            row_step,
            detail_step,
            len,
            expansion,
        }
    }

    fn detail_top(&self, row: usize) -> f32 {
        (row + 1) as f32 * self.row_step - ROW_FOOTER - 4.0
    }

    /// The line beside the opened details, from top to bottom.
    pub(super) fn detail_line(&self, parent: usize) -> egui::Rangef {
        let top = self.detail_top(parent);
        egui::Rangef::new(top - 3.0, top + self.inserted_height() + 1.0)
    }

    fn inserted_height(&self) -> f32 {
        self.expansion
            .map_or(0.0, |(_, len)| len as f32 * self.detail_step)
    }

    pub(super) fn height(&self) -> f32 {
        self.len as f32 * self.row_step + self.inserted_height()
    }

    pub(super) fn row_top(&self, index: usize) -> f32 {
        let extra = self
            .expansion
            .filter(|(after, _)| index > *after)
            .map_or(0.0, |_| self.inserted_height());
        index as f32 * self.row_step + extra
    }

    pub(super) fn visible_rows(&self, y: Range<f32>) -> Range<usize> {
        let row_space = |point: f32| {
            let extra = self.expansion.map_or(0.0, |(after, _)| {
                (point - self.detail_top(after)).clamp(0.0, self.inserted_height())
            });
            (point - extra) / self.row_step
        };
        let start = (row_space(y.start).floor() as usize).saturating_sub(1);
        let end = ((row_space(y.end).ceil() as usize).saturating_add(1)).min(self.len);
        start.min(end)..end
    }

    pub(super) fn visible_details(&self, y: Range<f32>) -> Range<usize> {
        let Some((after, len)) = self.expansion else {
            return 0..0;
        };
        let top = self.detail_top(after);
        let row = |point: f32| (point - top) / self.detail_step;
        let start = (row(y.start).floor() as usize).min(len);
        let end = (row(y.end).ceil() as usize).min(len);
        start.min(end)..end
    }

    pub(super) fn detail_bottom(&self, parent: usize) -> f32 {
        self.detail_top(parent) + self.inserted_height() + 10.0
    }

    pub(super) fn detail_row_top(&self, parent: usize, index: usize) -> f32 {
        self.detail_top(parent) + index as f32 * self.detail_step
    }
}

pub(super) fn show_share(ui: &mut Ui, share: &Share<'_>, total: u64) {
    let source = share.source.unwrap_or(share.label);
    let language = desktop_locale::language(ui);
    let mode = detail_tokens::Mode::read(ui);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let look = Look::of(ui);
        let body = TextStyle::Body.resolve(ui.style()).size;
        let text = |text: &str, points: f32, color| {
            RichText::new(text)
                .monospace()
                .size(body * points / 11.0)
                .color(color)
        };
        let count = mode.count(share.tokens, language);
        let count = text(&count, 11.0, look.text.gamma_multiply(0.85));
        mode.label(ui, count, |language| language.count(share.tokens));
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(15.0);
            let (dot, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
            let center = dot.center() + egui::vec2(1.5, 0.0);
            ui.painter().circle_filled(center, 3.5, share.color);
            let denominator = u128::from(total.max(1));
            let percent = (u128::from(share.tokens) * 100 + denominator / 2) / denominator;
            let percent = format!("{}%", language.count(percent));
            let percent = text(&percent, 10.0, look.muted.gamma_multiply(0.6));
            let name = text(share.label, 11.0, look.muted);
            let width = |text: RichText| {
                egui::WidgetText::from(text)
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Extend),
                        f32::INFINITY,
                        TextStyle::Small,
                    )
                    .size()
                    .x
            };
            let name_width = width(name.clone()).min(
                (ui.available_width() - width(percent.clone()) - ui.spacing().item_spacing.x)
                    .max(0.0),
            );
            let (_, bounds) = ui.allocate_space(egui::vec2(
                name_width,
                ui.text_style_height(&TextStyle::Small),
            ));
            let mut name_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("share-label")
                    .max_rect(bounds),
            );
            name_ui.set_clip_rect(ui.clip_rect().intersect(bounds));
            let mut label = egui::Label::new(name).truncate();
            if share.label != source {
                label = label.sense(egui::Sense::focusable_noninteractive());
            }
            let response = name_ui.add(label);
            if share.label != source {
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Label,
                        ui.is_enabled(),
                        format!("{} ({source})", share.label),
                    )
                });
            }
            response.on_hover_text(source);
            ui.small(percent);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Tokens, Tool};
    use crate::windows::appearance::Palette;

    #[test]
    fn project_focus_id_is_independent_of_visible_rows() {
        let context = egui::Context::default();
        let target = Project::new(Some("target".into()), "Target".into());
        let other = Project::new(Some("other".into()), "Other".into());
        let run = |leading_row| {
            let mut id = None;
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                if leading_row {
                    show(ui, &other, &other.name, "$0.00", false, 1, &[]);
                }
                id = Some(show(ui, &target, &target.name, "$0.00", false, 1, &[]).id);
            });
            output.textures_delta.clear();
            id.unwrap()
        };
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn row_click_and_compact_count_toggle_are_independent() {
        let context = egui::Context::default();
        detail_tokens::configure(&context, true, crate::desktop_ui::Units::Western);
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
                    let row = show(ui, &project, &project.name, "$0.12", false, 1_400, &[]);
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

        detail_tokens::configure(&context, false, crate::desktop_ui::Units::Western);
        let (_, _, [count, _]) = run(Vec::new());
        assert!(click(count).0);
    }

    #[test]
    fn viewport_skips_large_hidden_project_and_share_lists() {
        let viewport = Viewport::new(60.0, 25.0, 10_000, Some((200, 1_000)));
        assert_eq!(viewport.row_top(200), 12_000.0);
        assert_eq!(viewport.detail_row_top(200, 0), 12_041.0);
        assert_eq!(viewport.row_top(201), 37_060.0);
        assert_eq!(viewport.height(), 625_000.0);
        let before = 1_000.0..1_500.0;
        assert!(viewport.visible_rows(before.clone()).len() < 12);
        assert!(viewport.visible_details(before).is_empty());
        let middle = 25_000.0..25_500.0;
        assert!(viewport.visible_rows(middle.clone()).len() < 4);
        assert_eq!(viewport.visible_details(middle).len(), 21);
        let after = 40_000.0..40_500.0;
        assert!(viewport.visible_rows(after.clone()).start > 201);
        assert!(viewport.visible_rows(after.clone()).len() < 12);
        assert!(viewport.visible_details(after).is_empty());
    }

    #[test]
    fn scales_both_breakdowns_against_the_largest_row() {
        use crate::windows::project_shares::Mode;
        let palette = Palette::for_dark(false);
        let aliases = Default::default();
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
            share_spans(&Mode::Tools.shares(&mixed, &aliases, palette), 350),
            [
                (palette.tool_color(Tool::Claude), 0.0..0.6),
                (palette.tool_color(Tool::Codex), 0.6..1.0)
            ]
        );
        // Both parts stay in proportion in a bar that would be too short to see.
        assert_eq!(
            share_spans(&Mode::Tools.shares(&mixed, &aliases, palette), 1_000_000)
                .last()
                .map(|(_, span)| (span.start / span.end, span.end)),
            Some((0.6, 0.02))
        );

        let mut half = Project::new(None, "Half".into());
        assert!(share_spans(&Mode::Tools.shares(&half, &aliases, palette), 350).is_empty());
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
        for mode in [Mode::Tools, Mode::Models] {
            assert_eq!(
                share_spans(&mode.shares(&half, &aliases, palette), 350),
                [
                    (palette.tool_color(Tool::Codex), 0.0..0.4),
                    (palette.secondary, 0.4..0.5)
                ]
            );
        }
    }
}
