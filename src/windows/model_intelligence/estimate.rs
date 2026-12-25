//! What the user's own usage would cost with the models A and B.

use super::{NARROW, Page, galley, text};
use crate::desktop_locale::Language;
use crate::desktop_plugins::model_intelligence::Profile;
use eframe::egui::{self, Color32, Galley, Rect, Role, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};
use std::sync::Arc;

/// An amount with two decimals, or up to six when `fine`.
fn dollars(language: Language, amount: f64, fine: bool) -> String {
    let mut text = language.money(amount.abs(), if fine { 6 } else { 2 });
    if fine {
        // Two decimals always stay.
        for _ in 0..4 {
            text.truncate(text.strip_suffix('0').unwrap_or(&text).len());
        }
    }
    let nothing = !text.contains(|letter: char| ('1'..='9').contains(&letter));
    let sign = if amount < 0.0 && !nothing { "-" } else { "" };
    match language {
        Language::Portuguese => format!("{sign}$\u{a0}{text}"),
        Language::Spanish => format!("{sign}{text}\u{a0}$"),
        _ => format!("{sign}${text}"),
    }
}

/// A line of small text and a line with a number.
struct Cell {
    lines: [Arc<Galley>; 2],
    /// The color of the model.
    dot: Option<Color32>,
    label: String,
}

impl Cell {
    fn height(&self) -> f32 {
        self.lines.iter().map(|line| line.size().y).sum::<f32>() + 4.0
    }

    fn draw(&self, ui: &mut Ui, place: Rect) {
        let id = ui.scope_id().with(&self.label);
        let cell = ui.interact(place, id, Sense::hover());
        cell.widget_info(|| WidgetInfo::labeled(Role::Label, true, &self.label));
        let mut at = pos2(place.left(), place.center().y - self.height() / 2.0);
        for (index, line) in self.lines.iter().enumerate() {
            let mut left = at.x;
            if let Some(color) = self.dot.filter(|_| index == 0) {
                let center = pos2(left + 3.5, at.y + line.size().y / 2.0);
                ui.painter().circle_filled(center, 3.5, color);
                left += 13.0;
            }
            let ink = Color32::PLACEHOLDER;
            ui.painter().galley(pos2(left, at.y), line.clone(), ink);
            at.y += line.size().y + 4.0;
        }
    }
}

pub(super) fn draw(ui: &mut Ui, page: &Page<'_>, profile: &Profile) {
    let (Some(active), Some(reference)) = (page.active, page.reference) else {
        return;
    };
    let words = &page.words;
    let look = page.look;
    let muted = look.readable();
    let language = page.language;
    let models = [active, reference].map(|index| page.rows[index].model);
    let costs = models.map(|model| profile.cost(model));
    let difference = costs[0] - costs[1];
    let amount = |value| dollars(language, value, difference.abs() < 0.01);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(look.overlay(0.045))
        .stroke(Stroke::new(1.0, look.line(0.06)))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(17, 13))
        .show(ui, |ui| {
            let room = ui.available_width();
            ui.set_width(room);
            let narrow = room <= NARROW - 72.0;
            let widths = if narrow {
                [(room - 20.0) / 2.0; 4]
            } else {
                [1.0, 1.2, 1.2, 1.0].map(|share| share * (room - 60.0) / 4.4)
            };
            let small = |value: &str, width: f32| galley(ui, value, 11.5, false, muted, width);
            let large = |value: &str, color, width| galley(ui, value, 17.0, true, color, width);
            let tokens = format!("{} {}", language.count(profile.total()), words.tokens);
            let mut cells = vec![Cell {
                label: format!("{} · {tokens}", words.estimate),
                lines: [
                    galley(ui, words.estimate, 13.0, true, look.text, widths[0]),
                    small(&tokens, widths[0]),
                ],
                dot: None,
            }];
            for (index, slot) in ["A", "B"].into_iter().enumerate() {
                let width = widths[index + 1];
                let name = format!("{slot} · {}", models[index].name);
                let cost = amount(costs[index]);
                cells.push(Cell {
                    label: format!("{name} · {cost}"),
                    lines: [small(&name, width - 13.0), large(&cost, look.text, width)],
                    dot: Some(page.color(models[index])),
                });
            }
            let sign = if difference > 0.0 { "+" } else { "" };
            let change = format!("{sign}{}", amount(difference));
            let color = if difference < 0.0 {
                look.success
            } else {
                look.text
            };
            cells.push(Cell {
                label: format!("{} · {change}", words.relative),
                lines: [
                    small(words.relative, widths[3]),
                    large(&change, color, widths[3]),
                ],
                dot: None,
            });
            let columns = if narrow { 2 } else { 4 };
            for (line, row) in cells.chunks(columns).enumerate() {
                let height = row.iter().map(Cell::height).fold(0.0, f32::max);
                let (rect, _) = ui.allocate_exact_size(vec2(room, height), Sense::hover());
                let mut left = rect.left();
                for (cell, width) in row.iter().zip(&widths[line * columns..]) {
                    let corner = pos2(left, rect.top());
                    cell.draw(ui, Rect::from_min_size(corner, vec2(*width, height)));
                    left += width + 20.0;
                }
                ui.add_space(10.0);
            }
            super::hairline(ui, look);
            ui.add_space(7.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(18.0, 5.0);
                for (label, tokens) in [
                    (words.input, profile.input),
                    (words.output, profile.output),
                    (words.read, profile.read),
                    (words.write, profile.write),
                    (words.unknown, profile.unknown),
                ] {
                    if tokens > 0 {
                        let part = format!("{label} {}", language.count(tokens));
                        let part = galley(ui, part, 11.5, false, muted, f32::INFINITY);
                        // A part that doesn't fit starts a line instead of breaking.
                        ui.add(egui::Label::new(part).extend());
                    }
                }
            });
            ui.add_space(10.0);
            text(ui, words.cost_note, 11.5, false, muted);
        });
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected texts are what `Intl.NumberFormat` writes, as in the plugin.
    #[test]
    fn amounts_follow_the_language() {
        for (language, expected) in [
            (
                Language::English,
                ["$1,234.50", "-$12,345.68", "$0.001235", "-$0.50", "$0.00"],
            ),
            (
                Language::Japanese,
                ["$1,234.50", "-$12,345.68", "$0.001235", "-$0.50", "$0.00"],
            ),
            (
                Language::Portuguese,
                [
                    "$\u{a0}1.234,50",
                    "-$\u{a0}12.345,68",
                    "$\u{a0}0,001235",
                    "-$\u{a0}0,50",
                    "$\u{a0}0,00",
                ],
            ),
            (
                Language::Spanish,
                [
                    "1234,50\u{a0}$",
                    "-12.345,68\u{a0}$",
                    "0,001235\u{a0}$",
                    "-0,50\u{a0}$",
                    "0,00\u{a0}$",
                ],
            ),
        ] {
            let amounts = [
                (1234.5, false),
                (-12345.678, false),
                (0.0012346, true),
                (-0.5, true),
                (0.0, true),
            ];
            let texts = amounts.map(|(amount, fine)| dollars(language, amount, fine));
            assert_eq!(texts, expected);
        }
    }
}
