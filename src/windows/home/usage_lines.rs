//! What the Tools, Models and Devices sections share: the heading and one line of usage.

use super::{jump_mark, text_column};
use crate::desktop_look::{Look, bold, icons};
use crate::windows::{appearance::Palette, detail_tokens, overflow_text, project_rows};
use eframe::egui::{self, RichText, Ui};

/// The name of a section with its view's icon at the end, after an optional note.
pub(in crate::windows) fn heading(
    ui: &mut Ui,
    title: &str,
    note: Option<&str>,
    icon: icons::Icon,
) -> egui::Rect {
    let quiet = Palette::workspace(ui).secondary;
    let row = ui.horizontal(|ui| {
        let title = bold(ui, title.to_uppercase());
        ui.label(title.color(ui.visuals().strong_text_color()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            jump_mark(ui, icon, quiet);
            if let Some(note) = note {
                ui.small(RichText::new(note).monospace().color(quiet));
            }
        });
    });
    row.response.rect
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

pub(in crate::windows) struct Line<'a> {
    pub(in crate::windows) name: &'a str,
    /// A short tag after the name.
    pub(in crate::windows) badge: Option<&'a str>,
    pub(in crate::windows) tokens: u128,
    pub(in crate::windows) share: Option<u8>,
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
        let size = egui::vec2(ui.available_width(), (font.size + 5.0).max(16.0));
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
                let share = format!("{share}%");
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
        let mut room = end + 7.0 - font.size * 5.7 - 6.0;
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
        let tokens = detail_tokens::compact(ui.ctx()).count(self.tokens);
        let count = end + 7.0 - font.size * 5.7;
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
