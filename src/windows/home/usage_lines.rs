//! What the Tools, Models and Devices sections share: the heading and one line of usage.

use super::{jump_mark, text_column};
use crate::desktop_look::{Look, bold, icons};
use crate::windows::number_roll::{self, Reading};
use crate::windows::{appearance::Palette, detail_tokens, overflow_text, project_rows};
use eframe::egui::{self, RichText, Ui};

/// The space between two lines of a section.
pub(in crate::windows) const LINE_GAP: f32 = 6.0;

pub(in crate::windows) fn line_height(size: f32) -> f32 {
    size * 1.2
}

/// The first line of a section, and the space before the rest.
pub(in crate::windows) fn heading_line(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> egui::Rect {
    let height = line_height(egui::TextStyle::Body.resolve(ui.style()).size);
    let size = egui::vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    add(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout)));
    ui.add_space(7.0 - ui.spacing().item_spacing.y);
    rect
}

/// The name of a section with its view's icon at the end, after an optional note.
pub(in crate::windows) fn heading(
    ui: &mut Ui,
    title: &str,
    note: Option<&str>,
    icon: icons::Icon,
) -> egui::Rect {
    let quiet = Palette::workspace(ui).secondary;
    heading_line(ui, |ui| {
        let title = bold(ui, title.to_uppercase());
        ui.label(title.color(ui.visuals().strong_text_color()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            jump_mark(ui, icon, quiet);
            if let Some(note) = note {
                ui.small(RichText::new(note).monospace().color(quiet));
            }
        });
    })
}

/// Why a section has no lines.
pub(in crate::windows) fn empty(ui: &mut Ui, reason: &str) {
    ui.small(RichText::new(reason).color(Palette::workspace(ui).secondary));
}

/// `part` of `total` in whole percent.
pub(in crate::windows) fn percent(part: u128, total: u128) -> u8 {
    match total {
        0 => 0,
        total => ((part * 100 + total / 2) / total).min(100) as u8,
    }
}

/// A share is unknown while a part of the total is.
pub(in crate::windows) type Share = Option<u8>;

pub(in crate::windows) struct Line<'a> {
    pub(in crate::windows) name: &'a str,
    /// A short tag after the name.
    pub(in crate::windows) badge: Option<&'a str>,
    /// `None` while they aren't known, which shows a dash.
    pub(in crate::windows) tokens: Option<u128>,
    /// In percent. Without one the counts are at the end of the line.
    pub(in crate::windows) share: Option<Share>,
    pub(in crate::windows) quiet: bool,
}

impl Line<'_> {
    /// `mark` draws the 10-point logo around its center.
    pub(in crate::windows) fn show(
        self,
        ui: &mut Ui,
        mark: impl FnOnce(&Ui, egui::Pos2, egui::Color32),
    ) -> egui::Rect {
        let palette = Palette::workspace(ui);
        let font = egui::FontId::monospace(egui::TextStyle::Body.resolve(ui.style()).size);
        let small = egui::FontId::monospace(font.size * 10.0 / 11.0);
        let size = egui::vec2(ui.available_width(), line_height(font.size));
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let (color, ink) = if self.quiet {
            (palette.secondary, palette.text.gamma_multiply(0.55))
        } else {
            (palette.text, palette.text)
        };
        let center = egui::pos2(rect.left() + 5.0, rect.center().y);
        mark(ui, center, ink);
        let right = rect.right();
        let end = match self.share {
            Some(share) => {
                let left = right - font.size * 3.1;
                let share = share.map_or_else(|| "—".to_owned(), |share| format!("{share}%"));
                let quiet = palette.secondary;
                text_column(
                    ui,
                    rect,
                    left..right,
                    &share,
                    &small,
                    quiet,
                    egui::Align::Max,
                );
                left - 7.0
            }
            None => right,
        };
        let left = rect.left() + 17.0;
        let tokens = self.tokens.map_or_else(
            || "—".to_owned(),
            |tokens| detail_tokens::compact(ui.ctx()).steady_count(tokens),
        );
        let number = ui
            .painter()
            .layout_no_wrap(tokens.clone(), font.clone(), color);
        // In a narrow window a name needs all of the space up to its number.
        let mut room = end - number.size().x - 6.0;
        let badge = self.badge.map(|text| project_rows::badge(ui, text));
        if let Some(badge) = &badge {
            let name = RichText::new(self.name).font(font.clone());
            let wide = overflow_text::width(ui, &name);
            let taken = badge.size().x + project_rows::BADGE_PADDING.x * 2.0 + 5.0;
            room = (room - taken).min(left + wide).max(left);
        }
        text_column(
            ui,
            rect,
            left..room,
            self.name,
            &font,
            color,
            egui::Align::Min,
        );
        if let Some(badge) = badge {
            let at = egui::pos2(room + 5.0, rect.center().y);
            project_rows::paint_badge(ui, at, badge, Look::of(ui));
        }
        let count = (end + 7.0 - font.size * 5.7).min(room + 6.0);
        let reading = Reading {
            id: ui.scope_id().with(("line", self.name)),
            value: self.tokens.unwrap_or(0),
            text: &tokens,
        };
        let layout = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), color)
        };
        let place = |text: &egui::Galley| {
            egui::pos2(end, rect.center().y) - egui::vec2(text.size().x, text.size().y / 2.0)
        };
        let rolls = number_roll::rolls(ui) && self.tokens.is_some();
        if number_roll::show(ui, &reading, (), color, rolls, layout, place) {
            return rect;
        }
        text_column(
            ui,
            rect,
            count..end,
            &tokens,
            &font,
            color,
            egui::Align::Max,
        );
        rect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_is_as_tall_as_in_javis() {
        let ctx = egui::Context::default();
        let mut heights = [0.0; 2];
        for (rows, height) in [2, 5].into_iter().zip(&mut heights) {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(11.0));
                ui.spacing_mut().item_spacing.y = LINE_GAP;
                let top = ui.cursor().top();
                ui.vertical(|ui| {
                    heading(ui, "Tools", None, icons::TOOLS);
                    for _ in 0..rows {
                        let line = Line {
                            name: "Codex",
                            badge: Some("you"),
                            tokens: Some(1),
                            share: Some(Some(50)),
                            quiet: false,
                        };
                        line.show(ui, |_, _, _| ());
                    }
                });
                crate::windows::home::rule(ui);
                *height = ui.cursor().top() - top;
            });
            output.textures_delta.clear();
        }
        // A 13.2 point heading, 7 below it, 13.2 point rows 6 apart, and 25 around the line.
        for (height, wanted) in heights.into_iter().zip([77.6, 135.2]) {
            assert!(
                (height - wanted).abs() < 0.3,
                "{height} instead of {wanted}"
            );
        }
    }
}
