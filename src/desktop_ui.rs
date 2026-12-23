use crate::desktop_locale::{self, Language, Text, group_digits};
use crate::desktop_look::display;
use eframe::egui::ThemePreference;
use eframe::egui::{self, Color32, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::fmt::Display;

// Windows Appearance has its own presets.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ThemeChoice {
    #[default]
    Dark,
    Light,
    System,
}

#[cfg_attr(windows, allow(dead_code))]
impl ThemeChoice {
    pub(crate) const CHOICES: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub(crate) fn label(self, system: &'static str) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => system,
        }
    }

    pub(crate) fn translated(self, language: Language, system: &'static str) -> &'static str {
        if language == Language::English {
            return self.label(system);
        }
        language.text(match self {
            Self::Dark => Text::Dark,
            Self::Light => Text::Light,
            Self::System => Text::ThemeSystem,
        })
    }

    pub(crate) fn preference(self) -> ThemePreference {
        match self {
            Self::Dark => ThemePreference::Dark,
            Self::Light => ThemePreference::Light,
            Self::System => ThemePreference::System,
        }
    }
}

#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn token_total(ui: &mut Ui, total: u128, text: Color32, secondary: Color32) {
    let language = desktop_locale::language(ui);
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    let size = body * ((ui.available_width() + 28.0) / 100.0).clamp(30.0 / 11.0, 46.0 / 11.0);
    ui.label(RichText::new(language.text(Text::TotalTokens)).color(secondary));
    let total = display(ui, language.count(total)).size(size);
    ui.label(total.line_height(Some(size * 1.1)).color(text));
}

pub(crate) fn usage_row(ui: &mut Ui, name: &str, tokens: impl Display) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(desktop_locale::language(ui).count(tokens)).strong());
        });
    });
}

pub(crate) fn format_tokens(tokens: impl Display) -> String {
    group_digits(&tokens.to_string(), ',')
}

pub(crate) fn compact_tokens(tokens: impl Into<u128>) -> String {
    let tokens = tokens.into();
    for (unit, size) in [("T", 1e12), ("B", 1e9), ("M", 1e6), ("K", 1e3)] {
        if tokens as f64 >= size {
            let amount = format!("{:.1}", tokens as f64 / size);
            return format!("{}{unit}", amount.trim_end_matches(".0"));
        }
    }
    tokens.to_string()
}

pub(crate) fn icon_pixels() -> Vec<u8> {
    let mut rgba = vec![0; 32 * 32 * 4];
    for y in 3_usize..29 {
        for x in 3_usize..29 {
            let corner_x = x.clamp(8, 23);
            let corner_y = y.clamp(8, 23);
            if x.abs_diff(corner_x).pow(2) + y.abs_diff(corner_y).pow(2) > 25 {
                continue;
            }
            let bar = ((8..12).contains(&x) && (17..24).contains(&y))
                || ((14..18).contains(&x) && (13..24).contains(&y))
                || ((20..24).contains(&x) && (8..24).contains(&y));
            let pixel = (y * 32 + x) * 4;
            let color = if bar {
                [132, 227, 175, 255]
            } else {
                [27, 35, 40, 255]
            };
            rgba[pixel..pixel + 4].copy_from_slice(&color);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_tokens_leave_out_an_empty_decimal() {
        for (tokens, text) in [
            (999_u128, "999"),
            (1_000, "1K"),
            (34_040, "34K"),
            (1_250_000, "1.2M"),
            (20_000_000_000, "20B"),
        ] {
            assert_eq!(compact_tokens(tokens), text);
        }
    }
}
