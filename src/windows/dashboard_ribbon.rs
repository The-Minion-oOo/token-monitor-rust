use super::appearance::Palette;
use super::detail_tokens;
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{self, bold, bold_font, icons, scaled};
use crate::usage::{ByTool, Tool};
use eframe::egui::{self, RichText, Ui};
use serde::Deserialize;
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum RibbonGrouping {
    #[default]
    Tools,
    Tokens,
}

impl RibbonGrouping {
    pub(super) fn label(self) -> Text {
        match self {
            Self::Tools => Text::RibbonTools,
            Self::Tokens => Text::RibbonTokens,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum TokenPart {
    CacheMiss,
    CacheRead,
    CacheWrite,
    Output,
    Unclassified,
}

impl TokenPart {
    const ALL: [Self; 5] = [
        Self::CacheMiss,
        Self::CacheRead,
        Self::CacheWrite,
        Self::Output,
        Self::Unclassified,
    ];

    fn label(self) -> Text {
        match self {
            Self::CacheMiss => Text::RibbonInput,
            Self::CacheRead => Text::RibbonCacheRead,
            Self::CacheWrite => Text::RibbonCacheWrite,
            Self::Output => Text::RibbonOutput,
            Self::Unclassified => Text::RibbonUnclassified,
        }
    }

    fn color(self, dark: bool, standalone: bool, palette: Palette) -> egui::Color32 {
        let rgb = egui::Color32::from_rgb;
        match self {
            Self::CacheMiss => rgb(115, 189, 245),
            Self::CacheRead if standalone && !dark => rgb(24, 121, 78),
            Self::CacheRead => rgb(183, 234, 212),
            Self::CacheWrite => rgb(179, 148, 244),
            Self::Output if standalone => rgb(244, 160, 115),
            Self::Output => palette.warning,
            Self::Unclassified => palette.secondary.gamma_multiply(0.6),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(untagged)]
enum RibbonKind {
    Tool(Tool),
    Part(TokenPart),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(super) struct RibbonSlice {
    kind: RibbonKind,
    tokens: u128,
    weight: u128,
}

impl RibbonSlice {
    fn color(self, standalone: bool, palette: Palette) -> egui::Color32 {
        match self.kind {
            RibbonKind::Tool(tool) => palette.tool_color(tool),
            RibbonKind::Part(part) => part.color(palette.dark, standalone, palette),
        }
    }
}

pub(super) struct Ribbon {
    pub(super) grouping: RibbonGrouping,
    parts: Option<[u128; 5]>,
    pub(super) slices: Vec<RibbonSlice>,
    standalone: bool,
}

impl Ribbon {
    pub(super) fn new(
        grouping: Option<RibbonGrouping>,
        parts: Option<[u128; 5]>,
        by_tool: Option<&ByTool<u128>>,
    ) -> Self {
        let standalone = grouping.is_some();
        let grouping = grouping.unwrap_or_default();
        let slices = match grouping {
            RibbonGrouping::Tokens => TokenPart::ALL
                .into_iter()
                .zip(parts.unwrap_or_default())
                .filter(|(_, tokens)| *tokens > 0)
                .map(|(part, tokens)| RibbonSlice {
                    kind: RibbonKind::Part(part),
                    tokens,
                    weight: tokens,
                })
                .collect(),
            RibbonGrouping::Tools if standalone || parts.is_some() => {
                let mut ranked: Vec<_> = by_tool
                    .into_iter()
                    .flat_map(|counts| Tool::ALL.into_iter().zip(counts.iter().copied()))
                    .filter(|(_, tokens)| *tokens > 0)
                    .collect();
                let total: u128 = ranked.iter().map(|(_, tokens)| *tokens).sum();
                if standalone {
                    ranked.sort_unstable_by_key(|(tool, tokens)| (Reverse(*tokens), tool.name()));
                } else {
                    ranked.sort_by_key(|(_, tokens)| Reverse(*tokens));
                }
                ranked
                    .into_iter()
                    .take(8)
                    .map(|(tool, tokens)| RibbonSlice {
                        kind: RibbonKind::Tool(tool),
                        tokens,
                        weight: if standalone {
                            ((tokens * 1000 + total / 2) / total).max(1)
                        } else {
                            tokens
                        },
                    })
                    .collect()
            }
            RibbonGrouping::Tools => Vec::new(),
        };
        Self {
            grouping,
            parts,
            slices,
            standalone,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.slices.is_empty() && self.parts.is_none()
    }

    pub(super) fn draw(&self, ui: &mut Ui, palette: Palette) {
        let language = desktop_locale::language(ui);
        let dark = palette.dark;
        if !self.slices.is_empty() || (!self.standalone && self.parts.is_some()) {
            let height = if self.standalone { 6.5 } else { 6.0 };
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), height),
                egui::Sense::hover(),
            );
            let gap = if self.standalone {
                (rect.width() / self.slices.len() as f32).min(2.0)
            } else {
                0.0
            };
            let minimum = if self.standalone { 3.0 } else { 0.0 };
            let widths = ribbon_widths(&self.slices, rect.width(), gap, minimum);
            let mut x = rect.left();
            for (index, (slice, width)) in self.slices.iter().zip(widths).enumerate() {
                let color = slice.color(self.standalone, palette);
                let (label, value) = match slice.kind {
                    RibbonKind::Tool(tool) => (
                        tool.name(),
                        detail_tokens::compact(ui.ctx()).count(slice.tokens),
                    ),
                    RibbonKind::Part(part) => {
                        (language.text(part.label()), language.count(slice.tokens))
                    }
                };
                let end = (x + width).min(rect.right());
                let segment = egui::Rect::from_min_max(
                    egui::pos2(x.min(end), rect.top()),
                    egui::pos2(end, rect.bottom()),
                );
                let corners = if self.standalone {
                    rounded_ends(index, self.slices.len())
                } else {
                    1.into()
                };
                ui.painter().rect_filled(segment, corners, color);
                ui.interact(
                    segment,
                    ui.scope_id().with(("overview-ribbon", index)),
                    egui::Sense::hover(),
                )
                .on_hover_text(format!("{label} · {value}"));
                x = end + gap;
            }
        }
        let Some([input, read, write, output, unclassified]) = self.parts else {
            return;
        };
        let units = detail_tokens::Mode::read(ui);
        let points = scaled(ui, 11.0);
        let size = |text: RichText| {
            if self.standalone {
                text.size(points)
            } else {
                text.small()
            }
        };
        let item = |ui: &mut Ui, label: &str, value: String| {
            if self.standalone {
                ui.label(size(RichText::new(label)).color(palette.readable()));
                ui.label(size(bold(ui, value)))
            } else {
                ui.small(format!("{label} {value}"))
            }
        };
        let gap = if self.standalone {
            14.0
        } else {
            ui.spacing().item_spacing.x
        };
        let labels = |ui: &mut Ui| {
            for (part, amount) in
                TokenPart::ALL
                    .into_iter()
                    .zip([input, read, write, output, unclassified])
            {
                if amount == 0 && (self.standalone || part == TokenPart::Unclassified) {
                    continue;
                }
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(dot, 2.0, part.color(dark, self.standalone, palette));
                let value = units.compact_count(amount, language);
                let labels = if self.standalone {
                    language
                } else {
                    Language::English
                };
                item(ui, labels.text(part.label()), value).on_hover_text(language.count(amount));
                ui.add_space(gap - 5.0);
            }
        };
        let cache = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if !self.standalone {
                let share = cache_share([input, read, write, output]);
                if let Some(value) = share {
                    let text = format!("{} {value}%", language.text(Text::RibbonCacheHit));
                    ui.small(RichText::new(text).color(palette.readable()));
                }
                return;
            }
            let Some(value) = cache_hit(language, input, read, write) else {
                return;
            };
            let label = language.text(Text::RibbonCacheHit);
            let icon = |ui: &mut Ui| {
                let (mark, _) =
                    ui.allocate_exact_size(egui::vec2(11.0, 11.0), egui::Sense::hover());
                icons::paint(ui.painter(), icons::BOLT, mark, palette.readable());
            };
            let label = size(RichText::new(label)).color(palette.readable());
            let value = size(bold(ui, value));
            if ui.layout().prefer_right_to_left() {
                ui.label(value);
                ui.label(label);
                icon(ui);
            } else {
                icon(ui);
                ui.label(label);
                ui.label(value);
            }
        };
        if self.standalone {
            ui.add_space(8.0);
        }
        let single_row = if self.standalone { 560.0 } else { 510.0 };
        if self.standalone {
            ui.spacing_mut().interact_size.y = 16.0;
        }
        let anatomy = if ui.available_width() > single_row {
            ui.horizontal(|ui| {
                labels(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), cache);
            })
        } else {
            ui.horizontal_wrapped(|ui| {
                labels(ui);
                cache(ui);
            })
        };
        if self.standalone {
            let amounts = [input, read, write, output, unclassified];
            if amounts.iter().any(|&amount| amount > 0) {
                anatomy_focus(ui, anatomy.response.rect, language, amounts, palette);
            }
        }
    }
}

fn anatomy_focus(
    ui: &Ui,
    rect: egui::Rect,
    language: Language,
    amounts: [u128; 5],
    palette: Palette,
) {
    let focus = ui.interact(
        rect,
        ui.scope_id().with("overview-anatomy"),
        egui::Sense::focusable_noninteractive(),
    );
    let title = language.text(Text::RibbonAnatomy);
    let details = || {
        TokenPart::ALL
            .into_iter()
            .zip(amounts)
            .filter(|(_, amount)| *amount > 0)
            .map(|(part, amount)| {
                format!("{} {}", language.text(part.label()), language.count(amount))
            })
            .collect::<Vec<_>>()
    };
    focus.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Label,
            true,
            format!("{title} · {}", details().join(" · ")),
        )
    });
    if focus.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            3.0,
            (1.0, palette.accent),
            egui::StrokeKind::Outside,
        );
        egui::Tooltip::for_widget(&focus).show(|ui| {
            for line in details() {
                ui.label(line);
            }
        });
    }
}

/// Only the ends of the whole bar are fully round.
fn rounded_ends(index: usize, count: usize) -> egui::CornerRadius {
    let [west, east] = [index == 0, index + 1 == count].map(|end| if end { 3 } else { 1 });
    egui::CornerRadius {
        nw: west,
        sw: west,
        ne: east,
        se: east,
    }
}

/// Each part of a total with its share, below a ribbon. Nothing when no part is known.
pub(super) fn composition(ui: &mut Ui, parts: [u128; 5]) {
    if parts[..4].iter().all(|&tokens| tokens == 0) {
        return;
    }
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    let total: u128 = parts.iter().sum();
    ui.add_space(19.0);
    ui.label(bold(ui, language.text(Text::RibbonAnatomy)).size(scaled(ui, 12.0)));
    ui.add_space(12.0);
    let ribbon = Ribbon::new(Some(RibbonGrouping::Tokens), Some(parts), None);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.5), egui::Sense::hover());
    let mut left = rect.left();
    let widths = ribbon_widths(&ribbon.slices, rect.width(), 2.0, 3.0);
    for (index, (slice, width)) in ribbon.slices.iter().zip(widths).enumerate() {
        let right = (left + width).min(rect.right());
        let segment = egui::Rect::from_x_y_ranges(left.min(right)..=right, rect.y_range());
        let corners = rounded_ends(index, ribbon.slices.len());
        ui.painter()
            .rect_filled(segment, corners, slice.color(true, palette));
        left = right + 2.0;
    }
    ui.add_space(10.0);
    for (part, tokens) in TokenPart::ALL.into_iter().zip(parts) {
        if tokens == 0 {
            continue;
        }
        let size = egui::vec2(ui.available_width(), scaled(ui, 29.0));
        let (row, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        let label = language.text(part.label());
        let count = units.compact_count(tokens, language);
        let share = format!("{:.1}%", 100.0 * tokens as f64 / total as f64);
        response.widget_info(|| {
            let name = format!("{label} · {count} · {share}");
            egui::WidgetInfo::labeled(egui::Role::Label, true, name)
        });
        let paint = ui.painter();
        let swatch = egui::Rect::from_center_size(
            row.left_center() + egui::vec2(4.0, 0.0),
            egui::Vec2::splat(8.0),
        );
        paint.rect_filled(swatch, 2.0, part.color(palette.dark, true, palette));
        let font = desktop_look::font(ui, 12.0);
        for (x, align, text, font, color) in [
            (
                row.left() + 16.0,
                egui::Align2::LEFT_CENTER,
                label,
                font,
                palette.text,
            ),
            (
                row.right() - scaled(ui, 57.0),
                egui::Align2::RIGHT_CENTER,
                &count,
                bold_font(ui, 12.0),
                palette.text,
            ),
            (
                row.right(),
                egui::Align2::RIGHT_CENTER,
                &share,
                desktop_look::font(ui, 11.5),
                palette.secondary,
            ),
        ] {
            let at = egui::pos2(x, row.center().y);
            paint.text(at, align, text, font, color);
        }
    }
}

pub(super) fn cache_hit(
    language: Language,
    input: u128,
    read: u128,
    write: u128,
) -> Option<String> {
    let prompt = input + read + write;
    if prompt == 0 {
        return None;
    }
    let hundredths = read * 10_000;
    let text = if read == prompt {
        "100%".to_owned()
    } else if hundredths >= 9_995 * prompt {
        format!(">{}%", language.decimal("99.9".to_owned()))
    } else if hundredths >= 9_950 * prompt {
        let tenths = (read * 1_000 + prompt / 2) / prompt;
        format!(
            "{}%",
            language.decimal(format!("{}.{}", tenths / 10, tenths % 10))
        )
    } else {
        format!("{}%", (read * 100 + prompt / 2) / prompt)
    };
    Some(text)
}

fn ribbon_widths(slices: &[RibbonSlice], width: f32, gap: f32, minimum: f32) -> Vec<f32> {
    let mut remaining = (width - gap * slices.len().saturating_sub(1) as f32).max(0.0);
    let minimum = minimum.min(remaining / slices.len().max(1) as f32);
    let mut total: u128 = slices.iter().map(|slice| slice.weight).sum();
    let mut clamped = vec![false; slices.len()];
    while let Some(index) = slices.iter().enumerate().position(|(index, slice)| {
        !clamped[index] && remaining * ((slice.weight as f64 / total as f64) as f32) < minimum
    }) {
        clamped[index] = true;
        total -= slices[index].weight;
        remaining = (remaining - minimum).max(0.0);
    }
    slices
        .iter()
        .zip(clamped)
        .map(|(slice, clamped)| {
            if clamped {
                minimum
            } else {
                remaining * (slice.weight as f64 / total as f64) as f32
            }
        })
        .collect()
}

pub(super) fn cache_share([input, read, write, _]: [u128; 4]) -> Option<u128> {
    let base = input + read + write;
    // Floating point, as in the desktop app: 34,500 of 60,000 is 57% in both.
    (base != 0).then(|| (read as f64 / base as f64 * 100.0).round() as u128)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hit_reserves_100_percent_for_exact_hits() {
        assert_eq!(
            cache_hit(Language::English, 4, 996, 0).as_deref(),
            Some("99.6%")
        );
        assert_eq!(
            cache_hit(Language::Portuguese, 1, 1999, 0).as_deref(),
            Some(">99,9%")
        );
        assert_eq!(
            cache_hit(Language::English, 0, 1, 0).as_deref(),
            Some("100%")
        );
        assert_eq!(
            cache_hit(Language::English, 200, 0, 0).as_deref(),
            Some("0%")
        );
        assert_eq!(cache_hit(Language::English, 0, 0, 0), None);
    }

    #[test]
    fn standalone_anatomy_focus_shows_exact_counts_at_both_widths_and_themes() {
        for width in [360.0, 980.0] {
            for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
                let ctx = egui::Context::default();
                ctx.set_visuals(visuals);
                let ribbon = Ribbon::new(
                    Some(RibbonGrouping::Tokens),
                    Some([12_345, 9, 0, 0, 0]),
                    None,
                );
                let mut focus_id = None;
                let mut text = Vec::new();
                for _ in 0..2 {
                    let mut out = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 400.0),
                            )),
                            focused: true,
                            ..Default::default()
                        },
                        |ui| {
                            let id = ui.scope_id().with("overview-anatomy");
                            ui.memory_mut(|memory| memory.request_focus(id));
                            focus_id = Some(id);
                            ribbon.draw(ui, Palette::workspace(ui));
                        },
                    );
                    out.textures_delta.clear();
                    fn record(shape: &egui::Shape, text: &mut Vec<String>) {
                        match shape {
                            egui::Shape::Text(paint) => text.push(paint.galley.text().to_owned()),
                            egui::Shape::Vec(shapes) => {
                                for shape in shapes {
                                    record(shape, text);
                                }
                            }
                            _ => (),
                        }
                    }
                    for shape in &out.shapes {
                        record(&shape.shape, &mut text);
                    }
                }
                assert!(ctx.memory(|memory| memory.has_focus(focus_id.unwrap())));
                assert!(text.iter().any(|value| value == "Input 12,345"), "{text:?}");
            }
        }
    }

    #[test]
    fn both_groupings_keep_positive_slices_and_layout_bounds() {
        let tools = crate::usage::core_counts(140, 120);
        let parts = [110, 80, 10, 60, 0];
        let grouped = Ribbon::new(Some(RibbonGrouping::Tools), Some(parts), Some(&tools));
        assert_eq!(
            grouped.slices,
            [
                RibbonSlice {
                    kind: RibbonKind::Tool(Tool::Codex),
                    tokens: 140,
                    weight: 538
                },
                RibbonSlice {
                    kind: RibbonKind::Tool(Tool::Claude),
                    tokens: 120,
                    weight: 462
                },
            ]
        );
        let grouped = Ribbon::new(Some(RibbonGrouping::Tokens), Some(parts), Some(&tools));
        assert_eq!(
            grouped
                .slices
                .iter()
                .map(|slice| (slice.kind, slice.weight))
                .collect::<Vec<_>>(),
            [
                (RibbonKind::Part(TokenPart::CacheMiss), 110),
                (RibbonKind::Part(TokenPart::CacheRead), 80),
                (RibbonKind::Part(TokenPart::CacheWrite), 10),
                (RibbonKind::Part(TokenPart::Output), 60),
            ]
        );
        for width in [25.0, 360.0, 1080.0] {
            let widths = ribbon_widths(&grouped.slices, width, 2.0, 3.0);
            assert!(widths.iter().all(|width| *width >= 3.0));
            assert!((widths.iter().sum::<f32>() + 6.0 - width).abs() < 0.001);
        }
        let unclassified = Ribbon::new(
            Some(RibbonGrouping::Tokens),
            Some([0, 0, 0, 0, 260]),
            Some(&tools),
        );
        assert_eq!(
            unclassified.slices[0].kind,
            RibbonKind::Part(TokenPart::Unclassified)
        );
        assert_eq!(unclassified.slices[0].tokens, 260);
        assert_eq!(cache_share([110, 80, 10, 60]), Some(40));
    }
}
